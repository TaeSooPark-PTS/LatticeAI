const assert = require("node:assert/strict");
const test = require("node:test");

const {
  groundingBadge,
  groundingLine,
  parseProposals,
  runReport,
  summarizeRun,
} = require("../vscode-extension/out/surface.js");

test("the extension starts with the editor and has a sidebar of its own", () => {
  const { activationEvents, contributes } = require("../vscode-extension/package.json");
  assert.ok(activationEvents.includes("onStartupFinished"), "files are checked before the first command");
  const [{ id }] = contributes.viewsContainers.activitybar;
  assert.match(id, /^[\w-]+$/);
  assert.deepEqual(Object.keys(contributes.views), [id]);
});

test("supported grounding reads as grounded and names its sources", () => {
  const badge = groundingBadge({
    grounding: {
      status: "supported",
      cited: [{ id: "n1", title: "예산 계획" }, { id: "n2", title: "회의 메모" }],
    },
  });
  assert.equal(badge.status, "supported");
  assert.equal(badge.icon, "$(check)");
  assert.deepEqual(badge.sources, ["예산 계획", "회의 메모"]);
  assert.match(groundingLine({ grounding: { status: "supported", cited: [{ title: "예산 계획" }] } }), /예산 계획/);
});

test("unsupported and no_context both read as not grounded", () => {
  for (const status of ["unsupported", "no_context"]) {
    const badge = groundingBadge({ grounding: { status, reason: "검색된 출처가 없습니다" } });
    assert.equal(badge.icon, "$(warning)");
    assert.deepEqual(badge.sources, []);
  }
});

test("a missing verdict is unknown, never grounded", () => {
  for (const payload of [null, {}, { grounding: {} }, { grounding: { status: "" } }]) {
    const badge = groundingBadge(payload);
    assert.equal(badge.status, "unknown");
    assert.equal(badge.icon, "$(question)");
  }
});

test("proposals parse from the wrapped list and keep their target path", () => {
  const rows = parseProposals({
    items: [
      {
        id: "item-1",
        title: "Update README.md",
        payload: { path: "README.md", change_class: "modify_existing" },
        created_at: "2026-07-27T00:00:00Z",
      },
      { id: "", title: "no id" },
      { id: "item-2", provenance: { path: "src/app.py", change_class: "delete" } },
    ],
  });
  assert.equal(rows.length, 2);
  assert.deepEqual(rows[0], {
    id: "item-1",
    title: "Update README.md",
    path: "README.md",
    changeClass: "modify_existing",
    createdAt: "2026-07-27T00:00:00Z",
  });
  assert.equal(rows[1].title, "src/app.py");
  assert.equal(rows[1].changeClass, "delete");
});

test("proposals tolerate a bare list and garbage payloads", () => {
  assert.equal(parseProposals([{ id: "a", title: "A" }]).length, 1);
  for (const bad of [null, undefined, 3, "x", {}]) {
    assert.deepEqual(parseProposals(bad), []);
  }
});

test("a NEEDS_REVIEW run is never summarized as success", () => {
  const summary = summarizeRun({
    status: "failed",
    final_state: "NEEDS_REVIEW",
    explanation: {
      ok: false,
      headline: { ko: "완료로 처리하지 않았습니다.", en: "Not marked complete." },
      details: [{ ko: "형식을 2번 틀렸습니다.", en: "Format broke twice." }],
    },
    steps: [
      { state: "EXECUTING", action: "write_file", args: { path: "a.html" }, result: { path: "a.html" } },
      { state: "EXECUTING", action: "parse_error" },
      { state: "VERIFYING", verdict: "PASS" },
    ],
    created_files: [{ path: "a.html" }],
  });
  assert.equal(summary.ok, false);
  assert.equal(summary.headline, "완료로 처리하지 않았습니다.");
  assert.deepEqual(summary.details, ["형식을 2번 틀렸습니다."]);
  assert.deepEqual(summary.files, ["a.html"]);
  assert.equal(summary.steps.length, 1);
  assert.match(summary.steps[0], /write_file — a\.html/);
});

test("DONE without an explanation still reads as success", () => {
  assert.equal(summarizeRun({ final_state: "DONE", steps: [] }).ok, true);
  assert.equal(summarizeRun({ final_state: "FAILED", steps: [] }).ok, false);
});

test("proposed and failed steps get distinct markers", () => {
  const summary = summarizeRun({
    final_state: "DONE",
    steps: [
      { state: "EXECUTING", action: "write_file", args: { path: "x.md" }, result: { proposed: true } },
      { state: "EXECUTING", action: "run_command", error: "BLOCKED: destructive" },
    ],
  });
  assert.match(summary.steps[0], /git-pull-request/);
  assert.match(summary.steps[1], /circle-slash/);
});

test("the run report carries state, headline, steps and files", () => {
  const report = runReport({
    final_state: "DONE",
    explanation: { ok: true, headline: { ko: "끝났습니다.", en: "Done." }, details: [] },
    steps: [{ state: "EXECUTING", action: "write_file", args: { path: "a.md" }, result: {} }],
    created_files: ["a.md"],
  });
  assert.match(report, /DONE/);
  assert.match(report, /끝났습니다\./);
  assert.match(report, /write_file/);
  assert.match(report, /a\.md/);
  assert.match(runReport({ final_state: "DONE" }, "en"), /DONE/);
});

test("English language selection picks the English explanation strings", () => {
  const summary = summarizeRun(
    { final_state: "NEEDS_REVIEW", explanation: { ok: false, headline: { ko: "한국어", en: "English" }, details: [] } },
    "en",
  );
  assert.equal(summary.headline, "English");
});


const { citedSourceIds, parseEvidenceActions, stepLine } = require("../vscode-extension/out/surface.js");

test("cited source ids come from the same grounding verdict the badge uses", () => {
  assert.deepEqual(
    citedSourceIds({ grounding: { status: "supported", cited: [{ id: "n1" }, { id: "n2" }] } }),
    ["n1", "n2"],
  );
  assert.deepEqual(
    citedSourceIds({ grounding: { status: "supported", source_ids: ["n3"] } }),
    ["n3"],
  );
  for (const bad of [null, {}, { grounding: {} }, { grounding: { cited: "nope" } }]) {
    assert.deepEqual(citedSourceIds(bad), []);
  }
});

test("evidence actions parse with localized labels and drop unusable rows", () => {
  const payload = {
    actions: [
      { id: "summary", kind: "chat", label: { ko: "요약 만들기", en: "Summarize" }, prompt: "P1" },
      { id: "document", kind: "file", label: { ko: "문서", en: "Document" }, prompt: "P2", suggested_path: "a.md" },
      { id: "broken", kind: "chat", label: { ko: "x", en: "x" } },
      { kind: "chat", label: { ko: "y", en: "y" }, prompt: "P3" },
    ],
  };
  const ko = parseEvidenceActions(payload, "ko");
  assert.deepEqual(ko.map((a) => a.id), ["summary", "document"]);
  assert.equal(ko[0].label, "요약 만들기");
  assert.equal(ko[1].suggestedPath, "a.md");
  assert.equal(parseEvidenceActions(payload, "en")[0].label, "Summarize");
  assert.deepEqual(parseEvidenceActions(null), []);
});

test("live step frames render with their phase, event and detail", () => {
  assert.match(stepLine({ phase: "plan", event: "planned", steps: 3 }), /plan\/planned/);
  assert.match(stepLine({ phase: "execute", event: "tool", action: "write_file", path: "a.html", ok: true }), /write_file/);
  assert.match(stepLine({ phase: "execute", event: "tool", action: "x", ok: false }), /failed/);
  assert.match(stepLine({ phase: "execute", event: "blocked", reason: "destructive" }), /circle-slash/);
  assert.match(stepLine({ phase: "verify", event: "verdict", verdict: "PASS" }), /verdict=PASS/);
  assert.match(stepLine({ phase: "future", event: "brand_new" }), /future\/brand_new/);
  assert.match(stepLine(null), /run\/step/);
});


const {
  artifactReport,
  parseArtifacts,
  parseModelRecommendation,
} = require("../vscode-extension/out/surface.js");

test("artifact cards carry the honesty flags a flat file list drops", () => {
  const cards = parseArtifacts({
    artifacts: [
      { kind: "file", path: "src/app.py", filename: "app.py", bytes: 2048, previewable: true, valid: true },
      { kind: "file", path: "src/index.html", filename: "index.html", bytes: 900, repaired: true, valid: true },
      { kind: "file", path: "broken.json", filename: "broken.json", bytes: 12, valid: false },
    ],
  }, "en");

  assert.equal(cards.length, 3);
  assert.equal(cards[0].repaired, false);
  assert.match(cards[0].detail, /2 KB/);
  assert.equal(cards[1].repaired, true);
  assert.match(cards[1].label, /wand/);
  assert.match(cards[1].detail, /auto-repaired/);
  assert.equal(cards[2].valid, false);
  assert.match(cards[2].detail, /failed validation/);
});

test("artifact parsing falls back to created_files without inventing detail", () => {
  const cards = parseArtifacts({ created_files: ["notes.md", { path: "plan.md" }] }, "en");
  assert.deepEqual(cards.map((card) => card.path), ["notes.md", "plan.md"]);
  for (const card of cards) {
    assert.equal(card.bytes, 0);
    assert.match(card.detail, /no artifact detail reported/);
  }
});

test("a run that produced nothing says so rather than rendering an empty list", () => {
  assert.deepEqual(parseArtifacts({}, "en"), []);
  assert.match(artifactReport({}, "en"), /no files produced/);
  assert.match(artifactReport({}, "ko"), /생성된 파일 없음/);
});

test("artifact report lists every produced file with its caveat", () => {
  const report = artifactReport({
    artifacts: [{ path: "a.py", filename: "a.py", bytes: 10, repaired: true, valid: true }],
  }, "en");
  assert.match(report, /a\.py/);
  assert.match(report, /auto-repaired/);
});

test("model recommendation is read from the server, never recomputed", () => {
  const advice = parseModelRecommendation({
    zero_config: {
      recommend: {
        model_id: "mlx-community/gemma-3-12b-it-4bit",
        runtime: "mlx",
        rationale: ["RAM 32GB", "실제 다운로드 및 로드 가능한 mlx 모델"],
      },
    },
  });
  assert.equal(advice.modelId, "mlx-community/gemma-3-12b-it-4bit");
  assert.equal(advice.runtime, "mlx");
  assert.equal(advice.rationale.length, 2);
});

test("no recommendation means no banner, not a made-up one", () => {
  assert.equal(parseModelRecommendation({}), null);
  assert.equal(parseModelRecommendation({ zero_config: {} }), null);
  assert.equal(parseModelRecommendation({ zero_config: { recommend: { runtime: "mlx" } } }), null);
  assert.equal(parseModelRecommendation(null), null);
});

const http = require("node:http");
const { LatticeAIClient } = require("../vscode-extension/out/client.js");

test("LatticeAIClient approvalTokenCache is single-use and attaches Bearer Authorization", async () => {
  const client = new LatticeAIClient("http://127.0.0.1:1", "tok-123");
  client.cacheApprovalToken("run-1", "secret-token");
  assert.equal(client.takeCachedApprovalToken("run-1"), "secret-token");
  assert.equal(client.takeCachedApprovalToken("run-1"), undefined, "token must be single-use");

  let receivedAuth = null;
  let receivedClient = null;
  const server = http.createServer((req, res) => {
    receivedAuth = req.headers.authorization || null;
    receivedClient = req.headers["x-lattice-client"] || null;
    if (req.url === "/health") {
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ status: "ok" }));
      return;
    }
    if (req.url === "/chat") {
      res.writeHead(502, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ detail: "upstream down" }));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  try {
    const port = server.address().port;
    const address = "http://127.0.0.1:" + port;
    client.setBaseUrl(address);
    await client.health();
    assert.equal(receivedAuth, null);
    client.connect(address, "tok-123");
    const health = await client.health();
    assert.equal(health.status, "ok");
    assert.equal(receivedAuth, "Bearer tok-123");
    assert.equal(receivedClient, "vscode", "every request names its client for the CSRF guard");

    await assert.rejects(async () => {
      for await (const _chunk of client.streamGenerate("hi")) {}
    }, /HTTP 502/);
  } finally {
    server.close();
  }
});

const moduleLoader = require("node:module");
const path = require("node:path");
const { terminalPlatform } = require("../vscode-extension/out/terminalPlatform.js");

const noEvent = () => ({ dispose() {} });
const fakeVSCode = {
  __esModule: true,
  window: { onDidChangeActiveTextEditor: noEvent, showInformationMessage: () => {} },
  workspace: { onDidCloseTextDocument: noEvent },
  ViewColumn: { One: 1, Beside: 2 },
  ConfigurationTarget: { Global: 1, Workspace: 2, WorkspaceFolder: 3 },
  EventEmitter: class { fire() {} dispose() {} },
  TreeItem: class {},
};
const originalLoad = moduleLoader._load;
let studio;
try {
  moduleLoader._load = function (name, ...args) {
    if (name === "vscode") return fakeVSCode;
    return originalLoad.call(this, name, ...args);
  };
  studio = Object.assign(
    {},
    require("../vscode-extension/out/editorActions.js"),
    require("../vscode-extension/out/approvals.js"),
    require("../vscode-extension/out/ChatPanel.js"),
    require("../vscode-extension/out/secrets.js"),
    require("../vscode-extension/out/studioTrees.js"),
    require("../vscode-extension/out/fileProposals.js"),
  );
} finally {
  moduleLoader._load = originalLoad;
}

test("Knowledge Garden escapes all server interpolation under a per-document nonce", () => {
  const injection = '<img src=x onerror="alert(1)">&\'';
  const input = {
    brain_dir: injection,
    structure: { [injection]: { description: injection, count: injection, recent: [injection] } },
  };
  const html = studio.renderGardenHTML(input);
  assert.equal(html.split("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;&amp;&#39;").length - 1, 5);
  assert.doesNotMatch(html, /<img|<script|unsafe-inline/);
  const styleNonce = html.match(/<style nonce="([^"]+)"/)[1];
  assert.ok(html.includes(`default-src 'none'; style-src 'nonce-${styleNonce}'`));
  assert.notEqual(studio.renderGardenHTML(input).match(/<style nonce="([^"]+)"/)[1], styleNonce);
  assert.match(studio.renderGardenHTML({ root: "/brain", folders: [{ name: "notes", files: [{ name: "test.md" }] }] }), /test\.md/);
});

test("repeated approval listings peek, and submitting consumes the cached token", async () => {
  let submitted;
  const client = new LatticeAIClient("http://127.0.0.1:4825");
  client.listApprovals = async () => ({ pending: [null, {}, { run_id: "run", goal: "Review plan" }] });
  client._post = async (route, body) => {
    assert.equal(route, "/agent/resume");
    submitted = body.approval_token;
    return { status: "approved" };
  };
  client.cacheApprovalToken("run", "single-use");
  for (let attempt = 0; attempt < 2; attempt++) {
    const approvals = await studio.fetchPendingApprovals(client);
    assert.equal(approvals.length, 1);
    assert.equal(approvals[0].token, "single-use");
    assert.equal(client.peekCachedApprovalToken("run"), "single-use");
  }
  await client.resumeAgent({ run_id: "run", approved: false });
  assert.equal(submitted, "single-use");
  assert.equal(client.peekCachedApprovalToken("run"), undefined);
});

test("an approval lists what will run as it will run", () => {
  assert.deepEqual(studio.plannedCalls([
    { action: "run_command", args: { command: "npm test", times: 2 }, description: "look around" },
    { action: "write_file", args: { path: "a.md", content: "long" } },
    { action: "computer_status" }, { action: 3 }, null,
  ]), ["run_command command=npm test times=2", "write_file path=a.md content=…", "computer_status"]);
  assert.deepEqual(studio.plannedCalls(undefined), []);
});

test("SecretStorage migration saves the effective token before clearing plaintext", async () => {
  const scopes = { globalValue: "  older-token ", workspaceValue: " current-token " };
  const events = [];
  let secret;
  const storage = {
    get: async () => secret,
    store: async (key, value) => {
      assert.equal(key, "ltcai.authToken");
      events.push(["store", value]);
      secret = value;
    },
  };
  const config = {
    inspect: () => scopes,
    update: async (key, value, scope) => {
      assert.equal(key, "authToken");
      assert.equal(value, undefined);
      assert.equal(secret, "current-token");
      events.push(["clear", scope]);
      delete scopes[scope === 1 ? "globalValue" : "workspaceValue"];
    },
  };
  assert.equal(await studio.migrateAuthToken(storage, config), "current-token");
  assert.equal(await studio.migrateAuthToken(storage, config), "current-token");
  assert.deepEqual(events, [["store", "current-token"], ["clear", 2], ["clear", 1]]);
  const failingStorage = { get: async () => undefined, store: async () => { throw new Error("locked"); } };
  scopes.globalValue = "preserve";
  await assert.rejects(studio.migrateAuthToken(failingStorage, config), /locked/);
  assert.equal(scopes.globalValue, "preserve");
});

test("first-open ChatPanel waits for ready, then sends the pending prompt once", async () => {
  const sent = [];
  const webview = {
    postMessage: async (message) => { sent.push(message); return true; },
    onDidReceiveMessage: (callback) => { webview.receive = callback; return noEvent(); },
  };
  let dispose;
  const panel = { webview, reveal() {}, onDidDispose(callback) { dispose = callback; } };
  fakeVSCode.window.createWebviewPanel = () => panel;
  const client = {
    getCurrentModel: async () => "local",
    async *streamGenerate(text) { assert.equal(text, "Recall this"); yield "Reply"; },
  };
  const uri = { fsPath: path.resolve(__dirname, "../vscode-extension") };
  studio.ChatPanel.createOrShow(uri, client);
  studio.ChatPanel.sendMessage("Prefill this");
  studio.ChatPanel.createOrShow(uri, client);
  assert.deepEqual(sent, []);
  const nonce = webview.html.match(/<script nonce="([^"]+)"/)[1];
  assert.ok(webview.html.includes(`script-src 'nonce-${nonce}'`));
  assert.ok(webview.html.includes(`<style nonce="${nonce}"`));
  assert.doesNotMatch(webview.html, /unsafe-inline|\.innerHTML/);
  await webview.receive({ type: "ready" });
  await webview.receive({ type: "ready" });
  assert.deepEqual(sent.filter(({ type }) => type === "prefill"), [{ type: "prefill", text: "Prefill this" }]);
  studio.ChatPanel.sendMessage("Recall this", "Recall this");
  await new Promise(setImmediate);
  assert.equal(sent.filter(({ type }) => type === "start").length, 1);
  assert.deepEqual(sent.find(({ type }) => type === "chunk"), { type: "chunk", chunk: "Reply" });
  dispose();
});

test("terminal guidance follows the extension host platform", () => {
  assert.equal(terminalPlatform("win32"), "Windows (PowerShell)");
  assert.equal(terminalPlatform("darwin"), "macOS (zsh)");
  assert.equal(terminalPlatform("linux"), "Linux (POSIX shell)");
  assert.equal(terminalPlatform(), terminalPlatform(process.platform));
});

test("tree memory normalization handles real payloads and missing fields", () => {
  const memories = [
    { id: "m1", title: "Project notes", content: "Content", kind: "workspace" },
    { id: "m2", content: "First line\nNext line" },
    null, { id: "m3", content: "" }, { content: "No ID" },
  ];
  const expected = [
    { id: "m1", title: "Project notes", content: "Content", kind: "workspace" },
    { id: "m2", title: "First line", content: "First line\nNext line", kind: "" },
  ];
  assert.deepEqual(studio.normalizeMemories(memories), expected);
  assert.deepEqual(studio.normalizeMemories({ memories }), expected);
  assert.deepEqual(studio.normalizeMemories({ memories: 2 }), []);
});

test("overwrites stage a proposal and reject stale bases before applying", async () => {
  const drafts = new studio.FileProposals();
  const uri = { toString: () => "file:///note.md" };
  let current = "original";
  let edits = 0;
  fakeVSCode.workspace.fs = { stat: async () => ({ type: 1 }) };
  fakeVSCode.workspace.openTextDocument = async () => ({ getText: () => current, positionAt: (n) => n });
  fakeVSCode.workspace.applyEdit = async (edit) => {
    edits++;
    current = edit.content;
    return true;
  };
  fakeVSCode.window.showTextDocument = async () => {};
  fakeVSCode.FileType = { File: 1 };
  fakeVSCode.WorkspaceEdit = class {
    replace(_uri, _range, content) { this.content = content; }
  };
  fakeVSCode.Range = class {};
  await studio.createOrStageFile(drafts, uri, "note.md", current, "first draft");
  assert.equal(edits, 0);
  const [first] = drafts.list();
  current = "changed elsewhere";
  await assert.rejects(drafts.decide(first.id, true), /changed/);
  assert.equal(edits, 0);
  await drafts.decide(first.id, false);
  assert.deepEqual(drafts.list(), []);
  await studio.createOrStageFile(drafts, uri, "note.md", current, "second draft");
  await drafts.decide(drafts.list()[0].id, true);
  assert.equal(current, "second draft");
  assert.equal(edits, 1);
  drafts.dispose();
});

test("stopping chat aborts an open HTTP stream and preserves split UTF-8 and grounding", async () => {
  const seen = [];
  let disconnected;
  const closed = new Promise((resolve) => { disconnected = resolve; });
  const server = http.createServer((_request, response) => {
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    const frame = Buffer.from('data: {"chunk":"한"}\n\n');
    const index = frame.indexOf(Buffer.from("한")) + 1;
    response.write(frame.subarray(0, index));
    setImmediate(() => {
      response.write(frame.subarray(index));
      response.write('data: {"grounding":{"status":"supported"}}\n\n');
    });
    response.on("close", disconnected);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const client = new LatticeAIClient(`http://127.0.0.1:${server.address().port}`);
    const stop = new AbortController();
    const options = { signal: stop.signal, onGrounding: (payload) => {
      seen.push(payload.grounding.status);
      stop.abort();
    } };
    await assert.rejects(async () => {
      for await (const chunk of client.streamGenerate("hi", undefined, undefined, undefined, options)) seen.push(chunk);
    }, { name: "AbortError" });
    await closed;
    assert.deepEqual(seen, ["한", "supported"]);
  } finally {
    server.close();
  }
});

test("Brain Chat renders Markdown as safe DOM and dispatches keyboard and code actions", () => {
  const { JSDOM } = require("jsdom");
  const { readFileSync } = require("node:fs");
  const html = readFileSync(path.resolve(__dirname, "../vscode-extension/chatPanel.html"), "utf8");
  const outgoing = [];
  const dom = new JSDOM(html, {
    runScripts: "dangerously",
    pretendToBeVisual: true,
    beforeParse(window) {
      window.acquireVsCodeApi = () => ({ postMessage: (message) => outgoing.push(message) });
      window.HTMLElement.prototype.scrollIntoView = () => {};
    },
  });
  const { document } = dom.window;
  const emit = (data) => dom.window.dispatchEvent(new dom.window.MessageEvent("message", { data }));
  assert.equal(outgoing[0].type, "ready");
  emit({ type: "context", label: "notes.md", version: 1 });
  document.getElementById("context").click();
  const input = document.getElementById("input");
  input.value = "Summarize";
  input.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "Enter", metaKey: true }));
  assert.equal(outgoing.at(-1).type, "send");
  assert.equal(outgoing.at(-1).contextVersion, 1);
  emit({ type: "start", text: "Summarize" });
  document.getElementById("stop").click();
  assert.equal(outgoing.at(-1).type, "stop");
  emit({ type: "chunk", chunk: '# Summary\n- **Point**\n<img src=x>\n```js\nconst value = "<tag>";\n```' });
  emit({ type: "done" });
  assert.equal(document.querySelector("article h2").textContent, "Summary");
  assert.equal(document.querySelector("article li strong").textContent, "Point");
  assert.equal(document.querySelector("article img"), null);
  assert.match(document.querySelector("article p").textContent, /<img src=x>/);
  const buttons = [...document.querySelectorAll("article button")];
  assert.deepEqual(buttons.map((button) => button.textContent), ["Copy code", "Insert code"]);
  buttons.forEach((button) => button.click());
  assert.deepEqual(outgoing.slice(-2).map(({ type, text }) => [type, text]), [
    ["copy", 'const value = "<tag>";'],
    ["insert", 'const value = "<tag>";'],
  ]);
  assert.equal(document.getElementById("send").disabled, false);
  dom.window.close();
});

test("a late approval cannot cross a server or token change", async () => {
  const client = new LatticeAIClient("http://localhost:4825");
  let finish;
  client._post = () => new Promise((resolve) => { finish = resolve; });
  const late = client.runAgent("plan");
  client.cacheApprovalToken("old", "previous");
  client.setBaseUrl("http://localhost:4826");
  assert.equal(client.takeCachedApprovalToken("old"), undefined);
  finish({ status: "waiting_approval", run_id: "late", approval: { token: "secret" } });
  await assert.rejects(late, /connection changed/);
  assert.equal(client.takeCachedApprovalToken("late"), undefined);
  client._streamEvents = async function* () {
    client.setAuthToken("changed");
    yield { event: "agent_step", data: {} };
  };
  await assert.rejects(client.runAgentLive("plan", () => assert.fail("stale step")), /connection changed/);
  client._streamEvents = async function* () {
    client.setBaseUrl("http://localhost:4827");
    yield { data: { chunk: "stale", grounding: {} } };
  };
  const stream = client.streamGenerate("hi", undefined, 10, 0, { onGrounding: () => assert.fail("stale citation") });
  await assert.rejects(stream.next(), /connection changed/);
});

test("grounding retains numeric source locations and partial extraction warnings", () => {
  const badge = require("../vscode-extension/out/surface.js").groundingBadge({
    grounding: { status: "supported", cited: [{ title: "quote", metadata: { page_number: 2, cell_range: "R2C2", truncated: true } }] },
  });
  assert.deepEqual(badge.sources, ["quote · page_number=2 · cell_range=R2C2 · truncated"]);
});

test("host discovery pairs only the loopback port it names", () => {
  const fs = require("node:fs");
  const os = require("node:os");
  const discovery = require("../vscode-extension/out/discovery.js");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "ltcai-discovery-"));
  const file = path.join(dir, "host.json");
  try {
    assert.equal(discovery.readHostDiscovery(file), undefined, "a missing file is no record");
    fs.writeFileSync(file, JSON.stringify({ schema: "other", origin: "http://127.0.0.1:4825", port: 4825, token: "x" }));
    assert.equal(discovery.readHostDiscovery(file), undefined, "a foreign schema is ignored");
    fs.writeFileSync(file, JSON.stringify({
      schema: "lattice.host.v1", origin: "http://127.0.0.1:4830", port: 4830, token: "tok", token_policy: "required",
    }));
    const source = fs.readFileSync(file);
    for (const origin of ["https://other.example:4830", "http://127.0.0.1:4825"]) {
      fs.writeFileSync(file, JSON.stringify({ ...JSON.parse(source), origin }));
      assert.equal(discovery.readHostDiscovery(file), undefined);
    }
    fs.writeFileSync(file, source);
    const record = discovery.readHostDiscovery(file);
    assert.deepEqual(record, { origin: "http://127.0.0.1:4830", port: 4830, token: "tok", tokenPolicy: "required" });
    assert.equal(discovery.defaultServerUrl(record), "http://127.0.0.1:4830");
    assert.equal(discovery.defaultServerUrl(null), discovery.DEFAULT_SERVER_URL);
    assert.equal(discovery.discoveredTokenFor("http://127.0.0.1:4830", record), "tok");
    assert.equal(discovery.discoveredTokenFor("http://localhost:4830/", record), "tok");
    assert.equal(discovery.discoveredTokenFor("http://127.0.0.1:4825", record), undefined, "another port gets nothing");
    assert.equal(discovery.discoveredTokenFor("https://lattice.example:4830", record), undefined, "a remote host gets nothing");
    assert.equal(discovery.discoveredTokenFor("not a url", record), undefined);
    assert.equal(discovery.discoveryPath({ LATTICEAI_HOST_DISCOVERY: file }), file);
    assert.equal(discovery.discoveryPath({ HOME: dir }), path.join(dir, ".ltcai", "host.json"));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("the open file is reported only after the owner switches it on, with its places that run code", async () => {
  const { createHash } = require("node:crypto");
  const on = noEvent;
  let setting;
  const document = {
    uri: { toString: () => "file:///work/a.rs" }, version: 4, languageId: "rust", isDirty: true, getText: () => "fn main() {}",
  };
  const vscode = {
    __esModule: true,
    window: {
      state: { focused: true }, activeTextEditor: { document }, activeTerminal: {},
      onDidChangeActiveTextEditor: on, onDidChangeActiveNotebookEditor: on, onDidChangeActiveTerminal: on, onDidChangeWindowState: on,
    },
    debug: { onDidChangeActiveDebugSession: on },
    workspace: {
      isTrusted: true, workspaceFolders: [{ uri: { toString: () => "file:///work" } }],
      onDidGrantWorkspaceTrust: on, onDidChangeTextDocument: on, onDidChangeConfiguration: on,
      getConfiguration: () => ({ inspect: () => setting }),
    },
  };
  let documents;
  try {
    moduleLoader._load = function (name, ...args) {
      return name === "vscode" ? vscode : originalLoad.call(this, name, ...args);
    };
    documents = require("../vscode-extension/out/documents.js");
  } finally {
    moduleLoader._load = originalLoad;
  }
  const reports = [];
  const reporter = new documents.DocumentReporter({ reportDocument: async (report) => reports.push(report) });
  try {
    for (setting of [undefined, { defaultValue: false }, { workspaceValue: true }]) await reporter.send();
    assert.deepEqual(reports, [], "a project cannot switch it on");
    setting = { globalValue: true };
    const before = Date.now();
    await reporter.send();
    const { revision } = reports[0].document;
    assert.ok(revision >= before && revision <= Date.now(), "a reopened file is never older than before");
    assert.deepEqual(reports, [{ client: "vscode", document: {
      file: "file:///work/a.rs", revision, sha256: createHash("sha256").update("fn main() {}").digest("hex"),
      language: "rust", unsaved: true, trusted: true, folders: ["file:///work"], places: ["terminal"],
    } }]);
    vscode.window.state.focused = false;
    await reporter.send();
    assert.equal(reports.length, 1, "only the window in front reports");
    vscode.window.state.focused = true;
    vscode.window.activeTextEditor = undefined;
    await reporter.send();
    assert.deepEqual(reports[1], { client: "vscode" });
    setting = {};
    await reporter.send();
    await reporter.send();
    assert.deepEqual(reports.slice(2), [{ client: "vscode", on: false }]);
  } finally {
    reporter.dispose();
  }
});

test("chat rejects an HTTP stream cut before its completion marker", async () => {
  const server = http.createServer((_request, response) => {
    response.writeHead(200, { "Content-Type": "text/event-stream" });
    response.end('data: {"chunk":"partial"}\n\n');
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const client = new LatticeAIClient("http://127.0.0.1:" + server.address().port);
    const stream = client.streamGenerate("hello");
    assert.equal((await stream.next()).value, "partial");
    await assert.rejects(stream.next(), /before completion/);
  } finally {
    server.close();
  }
});

test("changing destinations clears authentication before a token lookup finishes", () => {
  const { LatticeAIClient } = require("../vscode-extension/out/client.js");
  const client = new LatticeAIClient("http://localhost:4825", "fixture-a");
  client.setBaseUrl("http://localhost:4826");
  assert.equal(client.authHeaders().Authorization, undefined);
  client.connect("http://localhost:4827", "fixture-c");
  assert.equal(client.authHeaders().Authorization, "Bearer fixture-c");
  client.setBaseUrl("");
  client.setAuthToken("stale");
  assert.equal(client.authHeaders().Authorization, undefined);
});
