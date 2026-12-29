const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const { JSDOM } = require("jsdom");

const extension = path.join(__dirname, "../browser-extension");
const describeSource = fs.readFileSync(path.join(extension, "describe-page.js"), "utf8");
const { browserName, createPageReporter, describeTab, isReadable, pageSwitches } = require("../browser-extension/pages.js");
const SHOP = "https://shop.example/cart";
const CHECKOUT = `<title>Shop</title><form id="pay" action="/pay" method="post">
  <label>Name <input name="who" value="Hana"></label>
  <input name="card" autocomplete="cc-number"><input type="hidden" name="token" value="s3cret">
  <button>Pay now</button><button formaction="https://other.example/pay">Pay there</button></form>
  <input name="search" placeholder="Search">`;

function openPage(html, url = SHOP, sendMessage = async () => ({})) {
  const { window } = new JSDOM(`<!doctype html>${html}`, { url, runScripts: "outside-only", pretendToBeVisual: true });
  window.Element.prototype.getBoundingClientRect = () => ({ width: 90, height: 20 });
  window.chrome = { runtime: { sendMessage } };
  return { window, look: () => structuredClone(JSON.parse(JSON.stringify(window.eval(describeSource)))) };
}

function browser({ tab = {}, frames, stored = { latticeCheckPages: true }, allowed = true }) {
  const requests = [];
  const session = {};
  const state = { tab: { id: 7, url: SHOP, title: "Shop", active: true, status: "complete", ...tab }, frames, answer: {} };
  const api = {
    i18n: { getUILanguage: () => "en" },
    storage: {
      local: { get: async () => ({ latticePort: 7700, latticeToken: "secret", ...stored }) },
      session: { get: async () => session, set: async (change) => Object.assign(session, change) },
    },
    permissions: { contains: async ({ origins }) => origins[0].includes("127.0.0.1") || allowed },
    tabs: { query: async () => [state.tab], get: async () => state.now ?? state.tab },
    scripting: {
      executeScript: async ({ files, target }) => {
        if (files[0] === "describe-page.js") {
          assert.equal(target.allFrames, true);
          return state.frames();
        }
        return [{ result: { title: state.tab.title, url: state.tab.url, text: state.text, selected_text: "" } }];
      },
    },
  };
  globalThis.chrome = api;
  globalThis.fetch = async (url, options) => {
    requests.push({ url, body: JSON.parse(options.body), headers: options.headers });
    return { ok: true, json: async () => state.answer };
  };
  return { api, requests, state };
}

const topFrame = (page) => () => [{ frameId: 0, documentId: "D1", result: page.look() }];

test("a page is described by its forms and never by what is typed into them", () => {
  const page = openPage(CHECKOUT);
  const told = page.look().page;
  assert.equal(told.url, SHOP);
  assert.equal(told.origin, "https://shop.example");
  assert.equal(told.title, "Shop");
  assert.deepEqual(told.forms.map(({ id, action }) => [id, action]), [["pay", "/pay"], ["pay-1", "https://other.example/pay"], ["page", undefined]]);
  assert.deepEqual(told.forms[0].submits, ["Pay now", "Pay there"]);
  assert.deepEqual(told.forms[0].fields.map(({ name, visible }) => [name, visible]), [["who", true], ["card", true], ["token", false]]);
  assert.doesNotMatch(JSON.stringify(told), /Hana|s3cret/);
});

test("places that run code are found, also inside shadow roots", () => {
  const places = (html, url) => openPage(html, url).look().page.places;
  assert.deepEqual(places("<p>text</p>"), []);
  for (const [html, place] of [
    ["<div class=xterm></div>", "terminal"], ["<div class=jp-Notebook></div>", "notebook"], ["<div class=jp-CodeConsole></div>", "console"],
    ["<div class=cm-editor></div>", "code_editor"], ["<div class=monaco-editor></div>", "code_editor"], ["<div id=noVNC_container></div>", "remote_screen"],
  ]) assert.deepEqual(places(html), [place], html);
  assert.deepEqual(places("<p></p>", "https://remotedesktop.google.com/access"), ["remote_screen"]);
  const page = openPage("<x-shell></x-shell>");
  page.window.document.querySelector("x-shell").attachShadow({ mode: "open" }).innerHTML = "<div class=xterm></div>";
  assert.deepEqual(page.look().page.places, ["terminal"]);
});

test("the revision grows only with a change, and a change is told once", async () => {
  const messages = [];
  const page = openPage(CHECKOUT, SHOP, async (message) => {
    messages.push({ ...message });
    return messages.length > 1 ? { stop: true } : {};
  });
  const settle = () => new Promise((done) => setTimeout(done, 650));
  const first = page.look().page.revision;
  assert.equal(page.look().page.revision, first);
  page.window.document.body.append("more words");
  await settle();
  assert.equal(messages.length, 0);
  page.window.document.querySelector("form").setAttribute("action", "/elsewhere");
  await settle();
  assert.deepEqual(structuredClone(messages), [{ lattice: "page-changed" }]);
  assert.ok(page.look().page.revision > first);
  page.window.document.body.insertAdjacentHTML("beforeend", "<div class=xterm></div>");
  await settle();
  page.window.document.body.insertAdjacentHTML("beforeend", "<div class=cm-editor></div>");
  await settle();
  assert.equal(messages.length, 2, "a page that was told to stop stays quiet");
  page.window.close();
});

test("the browser's own address goes beside what the page says", async () => {
  const page = openPage(CHECKOUT);
  const { api, state } = browser({ frames: topFrame(page) });
  const seen = await describeTab(state.tab, api);
  assert.deepEqual(seen.document.sender, { url: SHOP, document_id: "D1", frame_id: 0 });
  assert.match(seen.document.page.sha256, /^[0-9a-f]{64}$/);
  state.now = { ...state.tab, url: "https://bank.example/" };
  const moved = await describeTab(state.tab, api);
  assert.equal(moved.document.sender.url, "https://bank.example/");
  assert.equal(moved.document.page.url, SHOP, "the host compares the two");
});

test("a frame with a terminal marks its page, and a frame that hides itself leaves the page unchecked", async () => {
  const page = openPage("<title>Shop</title>");
  const terminal = openPage("<div class=xterm></div>", "https://frames.example/");
  const { api, state } = browser({ frames: () => [...topFrame(page)(), { frameId: 4, result: terminal.look() }] });
  assert.deepEqual((await describeTab(state.tab, api)).document.page.places, ["terminal"]);
  state.frames = () => [...topFrame(page)(), { frameId: 4, result: null }];
  assert.equal(await describeTab(state.tab, api), null);
});

test("nothing is read or sent until a switch is on and sites are allowed", async () => {
  const page = openPage(CHECKOUT);
  for (const [stored, allowed] of [[{}, true], [{ latticeCheckPages: true, latticeCollectPages: true }, false]]) {
    const { api, requests } = browser({ frames: () => assert.fail("read a page"), stored, allowed });
    assert.deepEqual(await pageSwitches(api), { check: false, collect: false });
    assert.deepEqual(await createPageReporter(api).send(), {});
    assert.equal(requests.length, 0);
  }
  page.window.close();
});

test("a private or unreadable tab is reported as unchecked, and a new tab as nothing", async () => {
  for (const [tab, body] of [
    [{ incognito: true }, { client: "chrome" }],
    [{ url: "chrome://settings/" }, { client: "chrome" }],
    [{ url: "file:///home/me/a.html" }, { client: "chrome" }],
    [{ url: "chrome://newtab/" }, { client: "chrome", on: false }],
  ]) {
    const { api, requests } = browser({ tab, frames: () => assert.fail("read a private page"), stored: { latticeCheckPages: true, latticeCollectPages: true } });
    await createPageReporter(api).send();
    assert.deepEqual(requests.map((request) => request.body), [body]);
  }
  assert.equal(isReadable({ id: 1, url: SHOP }), true);
});

test("an unchanged page is reported once, and turning off tells the application", async () => {
  const { api, requests } = browser({ frames: topFrame(openPage(CHECKOUT)) });
  const pages = createPageReporter(api);
  await pages.send();
  await pages.send();
  assert.equal(requests.length, 1);
  assert.equal(requests[0].url, "http://127.0.0.1:7700/api/documents/reports");
  assert.equal(requests[0].headers.Authorization, "Bearer secret");
  await pages.stop();
  assert.deepEqual(requests[1].body, { client: "chrome", on: false });
});

test("text is kept once, in measure, and never from a page with a password", async () => {
  const collecting = { latticeCollectPages: true };
  const { api, requests, state } = browser({ frames: topFrame(openPage(CHECKOUT)), stored: collecting });
  state.text = "가".repeat(60_000);
  state.answer = { outcome: "off" };
  assert.equal((await createPageReporter(api).send()).collected.outcome, "off");
  state.answer = { outcome: "kept", kept: 1 };
  await createPageReporter(api).send();
  await createPageReporter(api).send();
  assert.equal(requests.length, 2, "text is offered again only while it was not kept");
  assert.equal(requests[1].url, "http://127.0.0.1:7700/api/observation/browser");
  const { text, ...rest } = requests[1].body;
  assert.deepEqual(rest, { browser: "chrome", url: SHOP, title: "Shop", private: false });
  assert.ok(Buffer.byteLength(text) <= 64 * 1024 && text.length > 21_000);

  const login = browser({ frames: topFrame(openPage("<title>Shop</title><form><input type=password name=p></form>")), stored: collecting });
  login.state.text = "Welcome back";
  await createPageReporter(login.api).send();
  assert.equal(login.requests.length, 0);
});

function openPopup({ allow, answer }) {
  const read = (name) => fs.readFileSync(path.join(extension, name), "utf8");
  const dom = new JSDOM(read("popup.html"), { url: "https://popup.example/popup.html", runScripts: "outside-only" });
  const stored = { latticePort: 7700, latticeLanguage: "en" };
  const calls = [];
  dom.window.chrome = {
    i18n: { getUILanguage: () => "en" },
    storage: { local: { get: async () => ({ ...stored }), set: async (change) => Object.assign(stored, change) } },
    permissions: {
      contains: async () => true,
      request: async ({ origins }) => { calls.push(["request", ...origins]); return allow; },
      remove: async ({ origins }) => { calls.push(["remove", ...origins]); return true; },
    },
    runtime: { sendMessage: async ({ lattice }) => { calls.push([lattice]); return answer; } },
  };
  dom.window.fetch = async () => ({ ok: true, json: async () => ({}) });
  dom.window.eval(["i18n.js", "runtime.js", "pages.js", "popup.js"].map(read).join("\n"));
  const press = async (id) => {
    dom.window.document.getElementById(id).click();
    await new Promise((done) => setTimeout(done, 20));
    return dom.window.document.getElementById("status").textContent;
  };
  return { dom, stored, calls, press, ready: new Promise((done) => setTimeout(done, 20)) };
}

test("both switches start off, ask for sites on a press and give the sites back", async () => {
  const popup = openPopup({ allow: true, answer: { checked: { checked: false, reason: "pack_is_off" } } });
  await popup.ready;
  const box = (id) => popup.dom.window.document.getElementById(id);
  assert.deepEqual([box("checkPages").checked, box("collectPages").checked], [false, false]);
  assert.match(await popup.press("checkPages"), /connector pack/);
  assert.equal(popup.stored.latticeCheckPages, true);
  assert.equal(await popup.press("checkPages"), "Switched off.");
  assert.equal(popup.stored.latticeCheckPages, false);
  assert.deepEqual(popup.calls.map((call) => call[0]), ["request", "report-page", "stop-checking", "remove"]);
  popup.dom.window.close();

  const refused = openPopup({ allow: false });
  await refused.ready;
  assert.match(await refused.press("collectPages"), /not allowed/);
  assert.equal(refused.stored.latticeCollectPages, undefined);
  assert.deepEqual(refused.calls.map((call) => call[0]), ["request"]);
  refused.dom.window.close();
});

test("the browser is named by its own agent string", () => {
  assert.equal(browserName("Mozilla/5.0 Chrome/140.0 Safari/537.36 Edg/140.0"), "edge");
  assert.equal(browserName("Mozilla/5.0 Gecko/20100101 Firefox/140.0"), "firefox");
  assert.equal(browserName("Mozilla/5.0 Chrome/140.0 Safari/537.36"), "chrome");
});

test("a late password control stops collection even after the form limit", async () => {
  const page = openPage("<input>".repeat(501));
  let checks = 0;
  const { api, requests, state } = browser({
    frames: () => {
      if (++checks === 2) page.window.document.body.insertAdjacentHTML("beforeend", "<input type=PassWord>");
      return topFrame(page)();
    },
    stored: { latticeCollectPages: true },
  });
  state.text = "do not collect";
  await createPageReporter(api).send();
  assert.equal(page.look().secret, true);
  assert.equal(requests.length, 0);
  page.window.close();
});
