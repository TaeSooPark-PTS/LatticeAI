const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const repo = path.resolve(__dirname, "..");
const popupHtml = fs.readFileSync(
  path.join(repo, "browser-extension", "popup.html"),
  "utf8",
);
const popupSource = fs.readFileSync(
  path.join(repo, "browser-extension", "popup.js"),
  "utf8",
);
const captureSource = fs.readFileSync(
  path.join(repo, "browser-extension", "capture-page.js"),
  "utf8",
);
const { JSDOM } = require("jsdom");
const extension = path.join(repo, "browser-extension");
const readAsset = (name) => fs.readFileSync(path.join(extension, name), "utf8");
const runtimeSource = readAsset("runtime.js");
const i18nSource = readAsset("i18n.js");
const { COPY, DEFAULT_LANGUAGE, extractServerLanguage, normalizeLanguage, resolveLanguage, t, hydrateLanguage } =
  require("../browser-extension/i18n.js");
const {
  DEFAULT_PORT, REQUEST_TIMEOUT_MS, RECALL_TIMEOUT_MS, approvalsView, fetchJsonWithTimeout,
  fetchWithTimeout, groundingView, normalizePort, capturePayload, citedSources,
} = require("../browser-extension/runtime.js");

function runCapture(text, selectedText = "", opts = {}) {
  const context = {
    Date,
    TextDecoder,
    TextEncoder,
    document: {
      title: "Unicode capture",
      body: { innerText: text },
    },
    location: { href: "https://example.test/page" },
    window: {
      getSelection() {
        if (opts.nullSelection) return null;
        return { toString: () => selectedText };
      },
    },
  };
  return vm.runInNewContext(captureSource, context);
}

test("browser extension requires a discovered or explicit port", () => {
  assert.equal(DEFAULT_PORT, "");
  assert.doesNotMatch(popupHtml, /id="port"[^>]*value="4825"/);
  assert.equal(normalizePort("4825"), 4825);
  assert.equal(normalizePort("0"), "");
  assert.equal(normalizePort("70000"), "");
  assert.equal(normalizePort("not-a-port"), "");
});

test("the browser runtime injects the byte-safe capture asset", () => {
  assert.match(runtimeSource, /files:\s*\["capture-page\.js"\]/);
  assert.equal(fs.existsSync(path.join(repo, "browser-extension", "capture-page.js")), true);
});

test("captured Unicode text stays within the backend's 4 MiB UTF-8 limit", () => {
  const maxBytes = 4 * 1024 * 1024;
  const payload = runCapture("한".repeat(Math.ceil(maxBytes / 3) + 10));
  const capturedBytes = Buffer.byteLength(payload.text, "utf8");

  assert.ok(capturedBytes <= maxBytes, `${capturedBytes} exceeds ${maxBytes}`);
  assert.ok(payload.text.length > 0);
  assert.equal(payload.text.includes("�"), false);
  assert.equal(payload.url, "https://example.test/page");
});

test("capture leaves text below the byte limit unchanged", () => {
  const text = "Lattice 한글 🧠";
  assert.equal(runCapture(text).text, text);
});

test("local requests are aborted at the configured timeout", async () => {
  let signal;
  const pendingFetch = (_url, options) => {
    signal = options.signal;
    return new Promise((_resolve, reject) => {
      signal.addEventListener(
        "abort",
        () => {
          const error = new Error("aborted");
          error.name = "AbortError";
          reject(error);
        },
        { once: true },
      );
    });
  };

  await assert.rejects(
    fetchWithTimeout("http://127.0.0.1:4825/health", {}, 5, pendingFetch),
    (error) => error.name === "AbortError",
  );
  assert.equal(signal.aborted, true);
  assert.equal(REQUEST_TIMEOUT_MS, 30_000);
});

test("a completed request clears its abort timer", async () => {
  let signal;
  const response = await fetchWithTimeout(
    "http://127.0.0.1:4825/health",
    {},
    5,
    async (_url, options) => {
      signal = options.signal;
      return { ok: true };
    },
  );

  assert.equal(response.ok, true);
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(signal.aborted, false);
});


test("popup markup exposes the recall and approval surfaces", () => {
  assert.match(popupHtml, /id="question"/);
  assert.match(popupHtml, /id="ask"/);
  assert.match(popupHtml, /data-testid="grounding"/);
  assert.match(popupHtml, /data-testid="approvals"/);
});

test("a supported verdict names the sources the answer used", () => {
  const view = groundingView({
    grounding: { status: "supported", cited: [{ title: "예산 계획" }, { title: "회의 메모" }] },
  });
  assert.equal(view.kind, "supported");
  assert.match(view.text, /예산 계획/);
  assert.match(view.text, /회의 메모/);
});

test("unsupported and no_context read as not grounded, with the server's reason", () => {
  for (const status of ["unsupported", "no_context"]) {
    const view = groundingView({ grounding: { status, reason: "검색된 출처가 없습니다" } });
    assert.equal(view.kind, "none");
    assert.match(view.text, /검색된 출처가 없습니다/);
  }
});

test("an absent or unknown verdict is never rendered as grounded", () => {
  for (const payload of [null, {}, { grounding: null }, { grounding: {} }, { grounding: { status: "weird" } }]) {
    const view = groundingView(payload);
    assert.equal(view.kind, "unknown");
    assert.doesNotMatch(view.text, /근거 있음/);
  }
});

test("pending approvals surface only when runs are actually waiting", () => {
  assert.equal(approvalsView({ pending: [] }), "");
  assert.equal(approvalsView(null), "");
  assert.equal(approvalsView({ pending: [{ nope: 1 }] }), "");
  assert.match(approvalsView({ pending: [{ run_id: "a" }, { run_id: "b" }] }), /2건/);
});

test("recall gets a longer timeout than a capture round-trip", () => {
  assert.ok(RECALL_TIMEOUT_MS > REQUEST_TIMEOUT_MS);
});

test("the extension still posts only to the local runtime", () => {
  assert.match(runtimeSource, /fetchJsonWithTimeout\(`http:\/\/127\.0\.0\.1:/);
  assert.match(runtimeSource, /redirect: "error"/);
});


test("every popup message exists in every language", () => {
  const languages = Object.keys(COPY);
  assert.ok(languages.length >= 2, "a catalog with one language is not a catalog");
  const keys = Object.keys(COPY[DEFAULT_LANGUAGE]);
  assert.ok(keys.length > 0);
  for (const language of languages) {
    for (const key of keys) {
      assert.ok(COPY[language][key], `${language} is missing ${key}`);
    }
    assert.deepEqual(
      Object.keys(COPY[language]).sort(),
      keys.slice().sort(),
      `${language} has keys the default language does not`,
    );
  }
});

test("no English entry contains Korean, and no Korean entry is untranslated English", () => {
  const hangul = /[가-힣]/;
  for (const [key, value] of Object.entries(COPY.en)) {
    assert.ok(!hangul.test(value), `en.${key} still contains Korean: ${value}`);
  }
  for (const [key, value] of Object.entries(COPY.ko)) {
    if (!/[A-Za-z]/.test(value)) continue;
    assert.notEqual(value, COPY.en[key], `ko.${key} is a copy of the English text`);
  }
});

test("language resolves from the browser and never to an unsupported one", () => {
  assert.equal(resolveLanguage(null, "en-GB"), "en");
  assert.equal(resolveLanguage(null, "ko-KR"), "ko");
  assert.equal(resolveLanguage(null, "fr-FR"), DEFAULT_LANGUAGE);
  assert.equal(resolveLanguage(null, ""), DEFAULT_LANGUAGE);
  assert.equal(resolveLanguage(null, undefined), DEFAULT_LANGUAGE);
  assert.equal(resolveLanguage("en", "ko-KR"), "en", "a stored choice outranks the browser");
});

test("normalizeLanguage accepts region tags and rejects everything else", () => {
  assert.equal(normalizeLanguage("EN_us"), "en");
  assert.equal(normalizeLanguage("ko"), "ko");
  assert.equal(normalizeLanguage("zh-CN"), null);
  assert.equal(normalizeLanguage(""), null);
  assert.equal(normalizeLanguage(null), null);
});

test("t interpolates and falls back to the key rather than showing nothing", () => {
  assert.equal(t("en", "approvals.pending", { count: 2 }), "⏳ 2 run(s) waiting for approval — approve them in the web app");
  assert.equal(t("ko", "approvals.pending", { count: 2 }), "⏳ 승인 대기 중인 실행 2건 — 웹 앱에서 승인하세요");
  assert.equal(t("en", "no.such.key"), "no.such.key");
});

test("the grounding badge speaks the popup's language", () => {
  const payload = { grounding: { status: "supported", cited: [{ title: "notes.md" }] } };
  assert.match(groundingView(payload, "en").text, /^Grounded — notes\.md$/);
  assert.match(groundingView(payload, "ko").text, /^근거 있음 — notes\.md$/);

  const none = { grounding: { status: "unsupported", reason: "no sources" } };
  assert.match(groundingView(none, "en").text, /^Not grounded — no sources$/);

  assert.equal(groundingView({}, "en").kind, "unknown");
  assert.equal(groundingView({}, "ko").kind, "unknown");
});

test("the approvals line speaks the popup's language", () => {
  const payload = { pending: [{ run_id: "r1" }, { run_id: "r2" }] };
  assert.match(approvalsView(payload, "en"), /2 run\(s\) waiting/);
  assert.match(approvalsView(payload, "ko"), /승인 대기 중인 실행 2건/);
  assert.equal(approvalsView({ pending: [] }, "en"), "");
});

test("popup keeps its Korean copy in the shared catalog", () => {
  assert.doesNotMatch(popupSource, /[가-힣]/);
});

test("extractServerLanguage syncs supported language from server settings or features", () => {
  assert.equal(extractServerLanguage(null), null);
  assert.equal(extractServerLanguage({ language: "en-US" }), "en");
  assert.equal(
    extractServerLanguage({
      features: [{ id: "ui_language", current: "ko-KR", default: "en" }],
    }),
    "ko",
  );
  assert.equal(
    extractServerLanguage({
      features: [{ id: "ui_language", current: "fr-FR" }],
    }),
    null,
  );
});

test("capture handles null getSelection without throwing and enforces UTF-8 byte limit on selection", () => {
  const nullSel = runCapture("Visible text", "", { nullSelection: true });
  assert.equal(nullSel.text, "Visible text");
  assert.equal(nullSel.selected_text, "");

  const bigSelected = runCapture("Body", "한".repeat(100_000));
  assert.ok(Buffer.byteLength(bigSelected.selected_text, "utf8") <= 200_000);
  assert.equal(bigSelected.selected_text.includes("\uFFFD"), false);
});

test("capture filters hidden and script elements on live DOM via TreeWalker", () => {
  const body = { tagName: "BODY", parentElement: null };
  const visibleEl = { tagName: "P", parentElement: body, hidden: false, getAttribute: () => null };
  const hiddenEl = { tagName: "DIV", parentElement: body, hidden: false, getAttribute: () => null, _display: "none" };
  const ariaHiddenEl = { tagName: "SPAN", parentElement: body, hidden: false, getAttribute: (k) => (k === "aria-hidden" ? "true" : null) };
  const scriptEl = { tagName: "SCRIPT", parentElement: body, hidden: false, getAttribute: () => null };
  const nodes = [
    { nodeValue: "Hello visible", parentElement: visibleEl },
    { nodeValue: "Secret hidden", parentElement: hiddenEl },
    { nodeValue: "Screen reader hidden", parentElement: ariaHiddenEl },
    { nodeValue: "console.log(1)", parentElement: scriptEl },
  ];
  let idx = 0;
  const payload = vm.runInNewContext(captureSource, {
    Date,
    TextDecoder,
    TextEncoder,
    NodeFilter: { SHOW_TEXT: 4 },
    document: {
      title: "Live DOM",
      body,
      createTreeWalker: () => ({ nextNode: () => nodes[idx++] || null }),
    },
    location: { href: "https://example.test/live" },
    window: {
      getSelection: () => null,
      getComputedStyle: (el) => ({ display: el._display || "block", visibility: "visible" }),
    },
  });
  assert.equal(payload.text, "Hello visible");
});

test("fetchWithTimeout forwards caller AbortSignal and fetchJsonWithTimeout guards slow body reads", async () => {
  const caller = new AbortController();
  let seenSignal;
  const p = fetchWithTimeout(
    "http://127.0.0.1:4825/health",
    { signal: caller.signal },
    5_000,
    (_url, options) => {
      seenSignal = options.signal;
      return new Promise((_res, rej) => {
        options.signal.addEventListener("abort", () => rej(new Error("caller-aborted")));
      });
    },
  );
  caller.abort();
  await assert.rejects(p, /caller-aborted/);
  assert.equal(seenSignal.aborted, true);

  await assert.rejects(
    fetchJsonWithTimeout(
      "http://127.0.0.1:4825/chat",
      {},
      15,
      async (_url, options) => ({
        ok: true,
        status: 200,
        json: () =>
          new Promise((_res, rej) => {
            options.signal.addEventListener("abort", () => {
              const e = new Error("body timed out");
              e.name = "AbortError";
              rej(e);
            });
          }),
      }),
    ),
    (err) => err.name === "AbortError",
  );
});

test("all static popup labels and attributes hydrate in English and Korean", () => {
  const { document } = new JSDOM(popupHtml).window;
  const labels = [...document.querySelectorAll("[data-i18n]")];
  assert.ok(labels.length >= 17);
  for (const element of document.querySelectorAll("title, h1, p, label, button, option")) {
    assert.ok(element.dataset.i18n, element.outerHTML);
  }
  for (const language of ["en", "ko"]) {
    hydrateLanguage(document, language);
    assert.equal(document.documentElement.lang, language);
    for (const element of labels) {
      const key = element.dataset.i18n;
      const attribute = element.dataset.i18nAttribute;
      assert.ok(COPY[language][key]);
      assert.equal(attribute ? element.getAttribute(attribute) : element.textContent, COPY[language][key]);
    }
  }
});

function browserHarness(fetch, chrome) {
  const context = vm.createContext({ AbortController, URL, TextEncoder, TextDecoder, setTimeout, clearTimeout, fetch, chrome });
  const run = (source) => vm.runInContext(source, context);
  return { context, run };
}

function jsonResponse(data) {
  return { ok: true, json: async () => data };
}

test("popup waits for stored port, language and token before checking features and approvals", async () => {
  let completeStorage;
  const storage = new Promise((resolve) => { completeStorage = resolve; });
  const received = [];
  const dom = new JSDOM(popupHtml, { url: "https://example.test/popup.html?ask=1" });
  const { context, run } = browserHarness(async (url, options) => {
    received.push({ url, token: options.headers.Authorization, language: options.headers["X-Lattice-Language"] });
    if (url.endsWith("/api/features")) return jsonResponse({ language: "ko" });
    if (url.endsWith("/agent/approvals")) return jsonResponse({ pending: [{ run_id: "r" }] });
    return jsonResponse({
      response: "Answer",
      grounding: { status: "supported", cited: [{ id: "n1", title: "<code>Plan</code>" }] },
      trace: { graph_nodes: [{ id: "n1", summary: "Budget plan", metadata: { url: "https://example.test/plan" } }] },
    });
  }, {
    i18n: { getUILanguage: () => "en-US" },
    storage: { local: { get: () => storage, set: async () => {} } },
    permissions: {
      contains: async (request) => {
        assert.equal(request.origins[0], "http://127.0.0.1:8001/*");
        return true;
      },
      request: async () => assert.fail("already granted"),
    },
  });
  run(i18nSource);
  run(runtimeSource);
  run(readAsset("pages.js"));
  run(popupSource);
  Object.assign(context, { document: dom.window.document, location: dom.window.location });
  const ready = run("initializePopup()");
  assert.deepEqual(received, []);
  completeStorage({ latticePort: 8001, latticeLanguage: "en", latticeToken: "secret" });
  await ready;
  assert.deepEqual(received, [
    { url: "http://127.0.0.1:8001/api/features", token: "Bearer secret", language: "en" },
    { url: "http://127.0.0.1:8001/agent/approvals", token: "Bearer secret", language: "ko" },
  ]);
  const { document } = dom.window;
  const question = document.getElementById("question");
  assert.equal(document.activeElement, question);
  assert.equal(document.getElementById("approvals").href, "http://127.0.0.1:8001/app#/review");
  question.value = "budget";
  question.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "Enter", shiftKey: true }));
  assert.equal(received.length, 2);
  question.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "Enter", metaKey: true }));
  await new Promise(setImmediate);
  assert.equal(received[2].url, "http://127.0.0.1:8001/chat");
  assert.equal(document.querySelector("#sources summary").textContent, "<code>Plan</code>");
  assert.equal(document.querySelector("#sources code"), null);
  assert.equal(document.querySelector("#sources a").href, "https://example.test/plan");
  dom.window.close();
});

test("custom port is requested on a user action and rejected grants block network calls", async () => {
  const dom = new JSDOM(popupHtml);
  const calls = [];
  let granted = false;
  const { context, run } = browserHarness(async (url) => {
    calls.push(url);
    return jsonResponse({});
  }, {
    i18n: { getUILanguage: () => "en" },
    storage: { local: {
      get: async () => ({ latticePort: 7000 }),
      set: async (values) => { calls.push(`stored:${values.latticePort}`); },
    } },
    permissions: {
      contains: async ({ origins }) => { calls.push("contains:" + origins[0]); return false; },
      request: async ({ origins }) => { calls.push("request:" + origins[0]); return granted; },
    },
  });
  for (const source of [i18nSource, runtimeSource, readAsset("pages.js"), popupSource]) run(source);
  Object.assign(context, { document: dom.window.document, location: dom.window.location });
  await run("initializePopup()");
  assert.ok(calls.length);
  assert.ok(calls.every((call) => call === "contains:http://127.0.0.1:7000/*"));
  const { document } = dom.window;
  const save = document.getElementById("save");
  document.getElementById("port").value = "7100";
  document.getElementById("port").dispatchEvent(new dom.window.Event("input"));
  save.click();
  await new Promise(setImmediate);
  assert.ok(calls.includes("request:http://127.0.0.1:7100/*"));
  assert.equal(calls.some((call) => call.startsWith("http://")), false);
  assert.match(document.getElementById("status").textContent, /Allow access/);
  granted = true;
  save.click();
  await new Promise(setImmediate);
  assert.ok(calls.includes("stored:7100"));
  dom.window.close();
});

test("capture modes retain only requested content, and tags fit the native ingest contract", () => {
  const page = runCapture("Full page content", "Short selection");
  const selected = capturePayload(page, true, "#work, 연구 계획, work");
  assert.equal(selected.text, "");
  assert.equal(selected.selected_text, "Short selection\n\n#work #연구-계획");
  assert.equal(capturePayload(page, false, "").text, "Full page content");
  assert.equal(capturePayload({ ...page, selected_text: "" }, true, "work"), null);
  const huge = capturePayload({ ...page, text: "한".repeat(2_000_000) }, false, "work");
  assert.ok(Object.values(huge).reduce((size, field) => size + Buffer.byteLength(field), 0) <= 4 * 1024 * 1024);
  assert.match(huge.text, /#work$/);
  assert.doesNotMatch(huge.text, /�/);
});

test("source chips omit unsafe navigation while retaining cited evidence", () => {
  assert.deepEqual(citedSources({
    grounding: { cited: [{ id: "n", title: "A note", url: "javascript:alert(1)" }] },
    trace: { graph_nodes: [{ id: "n", summary: "Safe text" }] },
  }), [{ title: "A note", url: "", excerpt: "Safe text" }]);
});

test("MV3 worker registers context actions, keyboard commands, and periodic approval badges", async () => {
  const listeners = new Map();
  const event = (name) => ({ addListener: (listener) => listeners.set(name, listener) });
  let granted = true;
  let confirm = true;
  let preview;
  const menus = [];
  const alarms = [];
  const badge = [];
  const opened = [];
  const requests = [];
  const { context, run } = browserHarness(async (url, options) => {
    requests.push({ url, options });
    if (url.endsWith("/agent/approvals")) return jsonResponse({ pending: [{ run_id: "r" }, { run_id: "s" }] });
    return jsonResponse({ status: "ok" });
  }, {
    i18n: { getUILanguage: () => "en" },
    runtime: { onInstalled: event("installed"), onStartup: event("startup"), getURL: (url) => url },
    storage: { local: { get: async () => ({ latticePort: 7700, latticeToken: "badge-secret" }) }, onChanged: event("storage") },
    permissions: { contains: async () => granted, onRemoved: event("removed") },
    action: {
      setBadgeText: async ({ text }) => badge.push(text),
      setBadgeBackgroundColor: async () => {},
      setTitle: async () => {},
    },
    alarms: {
      get: async () => undefined, create: async (name) => alarms.push(name), onAlarm: event("alarm"),
    },
    contextMenus: {
      removeAll: async () => {}, create: (menu) => menus.push(menu), onClicked: event("menu"),
    },
    commands: { onCommand: event("command") },
    tabs: { create: async (tab) => opened.push(tab) },
    scripting: { executeScript: async ({ args }) => {
      if (!args) return [{ result: runCapture("Page content") }];
      preview = args[0];
      if (confirm === "revoke") granted = false;
      return [{ result: Boolean(confirm) }];
    } },
  });
  context.importScripts = (...paths) => paths.forEach((asset) => run(readAsset(asset)));
  run(readAsset("background.js"));
  await listeners.get("installed")();
  assert.deepEqual(menus.map(({ id, title }) => [id, title]), [
    ["save-page", "Save page to Lattice Brain"],
    ["save-selection", "Save selection to Lattice Brain"],
    ["ask-brain", "Ask Lattice Brain"],
  ]);
  assert.equal(alarms[0], "lattice-approvals");
  assert.equal(badge.at(-1), "2");
  assert.equal(requests[0].options.headers.Authorization, "Bearer badge-secret");
  await listeners.get("menu")({ menuItemId: "save-selection", pageUrl: "https://example.test/", selectionText: "Only this" }, { id: 1 });
  assert.equal(JSON.parse(requests.at(-1).options.body).selected_text, "Only this");
  assert.equal(badge.at(-1), "✓");
  assert.match(preview, /https:\/\/example.test\/\nOnly this/);
  const count = requests.length;
  for (confirm of [false, "revoke", true]) {
    await listeners.get("command")("save-page", { id: 1 });
    assert.equal(requests.length, count);
  }
  granted = true;
  await listeners.get("command")("save-page", { id: 1 });
  assert.equal(JSON.parse(requests.at(-1).options.body).text, "Page content");
  await listeners.get("command")("ask-brain", { id: 1 });
  assert.equal(opened[0].url, "popup.html?ask=1");
  await listeners.get("alarm")({ name: "lattice-approvals" });
  assert.equal(badge.at(-1), "2");
  const manifest = JSON.parse(readAsset("manifest.json"));
  assert.equal(manifest.background.service_worker, "background.js");
  assert.deepEqual(Object.keys(manifest.commands), ["save-page", "ask-brain"]);
  for (const size of [16, 48, 128]) {
    const icon = fs.readFileSync(path.join(extension, manifest.icons[size]));
    assert.equal(icon.readUInt32BE(16), size);
    assert.equal(icon.readUInt32BE(20), size);
  }
});

test("native discovery is scoped to one Chrome ID and one loopback origin", async (t) => {
  const { install, discover } = require("../bin/browser-host.cjs");
  const home = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "lattice-browser-"));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  assert.throws(() => install("*", home, "linux"));
  const id = "a".repeat(32);
  install(id, home, "linux");
  const manifest = JSON.parse(fs.readFileSync(path.join(home, ".config/google-chrome/NativeMessagingHosts/ai.lattice.discovery.json")));
  const origin = `chrome-extension://${id}/`;
  assert.deepEqual(manifest.allowed_origins, [origin]);
  const file = path.join(home, "host.json");
  const record = { schema: "lattice.host.v1", port: 7865, token: "test", origin: "http://127.0.0.1:7865" };
  fs.writeFileSync(file, JSON.stringify(record));
  const body = Buffer.from(JSON.stringify({ action: "discover" }));
  const header = Buffer.alloc(4);
  header.writeUInt32LE(body.length);
  const reply = require("node:child_process").execFileSync(process.execPath, [manifest.path, origin], {
    input: Buffer.concat([header, body]), env: { ...process.env, LATTICEAI_HOST_DISCOVERY: file }, timeout: 5000,
  });
  assert.equal(reply.readUInt32LE(), reply.length - 4);
  const host = JSON.parse(reply.subarray(4));
  assert.deepEqual(host, { port: 7865, token: "test" });
  const api = {
    storage: { local: { get: async () => ({}) } },
    i18n: { getUILanguage: () => "en" },
    runtime: { sendNativeMessage: async () => host },
  };
  assert.deepEqual(await require("../browser-extension/runtime.js").loadSettings(api), { ...host, language: "en", native: true });
  for (const change of [{ origin: "http://example.org:7865" }, { port: 1 }, { token: null }, { schema: "unknown" }]) {
    fs.writeFileSync(file, JSON.stringify({ ...record, ...change }));
    assert.equal(discover(file), null);
  }
});
