const pagesRuntime = typeof module === "undefined"
  ? { hasPortPermission, localRequest, loadSettings, trimUtf8, readTab }
  : require("./runtime.js");
const ALL_PAGES = { origins: ["http://*/*", "https://*/*"] };
const PAGE_REPORT_PATH = "/api/documents/reports";
const PAGE_TEXT_PATH = "/api/observation/browser";
const MAX_PAGE_TEXT_BYTES = 64 * 1024;
const HEARTBEAT_MS = 50_000;
const NEW_TABS = /^(?:chrome|edge):\/\/(?:newtab|new-tab-page)\/?$|^about:(?:newtab|home)$/;

function browserName(agent = navigator.userAgent) {
  if (/\bEdg\//.test(agent)) return "edge";
  return /\bFirefox\//.test(agent) ? "firefox" : "chrome";
}

async function digest(text) {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

async function pageSwitches(api = chrome) {
  const stored = await api.storage.local.get(["latticeCheckPages", "latticeCollectPages"]);
  if (!stored.latticeCheckPages && !stored.latticeCollectPages) return { check: false, collect: false };
  const allowed = await api.permissions.contains(ALL_PAGES);
  return { check: allowed && stored.latticeCheckPages === true, collect: allowed && stored.latticeCollectPages === true };
}

function isReadable(tab) {
  return Number.isInteger(tab?.id) && !tab.incognito && /^https?:\/\//.test(tab.url || "");
}

async function describeTab(tab, api = chrome) {
  if (!isReadable(tab)) return null;
  const frames = await api.scripting.executeScript({
    target: { tabId: tab.id, allFrames: true },
    files: ["describe-page.js"],
  }).catch(() => []);
  const top = frames.find((frame) => frame.frameId === 0);
  if (!top || frames.some((frame) => !frame.result?.page)) return null;
  const now = await api.tabs.get(tab.id).catch(() => null);
  if (!isReadable(now)) return null;
  const places = [...new Set(frames.flatMap((frame) => frame.result?.page?.places ?? []))];
  const page = { ...top.result.page, places };
  page.sha256 = await digest(JSON.stringify(page));
  return {
    secret: frames.some((frame) => frame.result?.secret),
    document: {
      sender: { url: now.url, document_id: top.documentId || `${tab.id}-${top.result.loaded}`, frame_id: 0 },
      page,
    },
  };
}

function createPageReporter(api = chrome) {
  let last = { key: "", at: 0, answer: null };
  let running = null;
  let again = false;

  async function check(settings, tab, seen) {
    const client = browserName();
    const body = NEW_TABS.test(tab?.url || "") ? { client, on: false }
      : seen ? { client, document: seen.document } : { client };
    const key = JSON.stringify(body);
    if (key === last.key && Date.now() - last.at < HEARTBEAT_MS) return last.answer;
    last = { key: "", at: 0, answer: null };
    const answer = await pagesRuntime.localRequest(settings, PAGE_REPORT_PATH, body);
    last = { key, at: Date.now(), answer };
    return answer;
  }

  async function collect(settings, tab, seen) {
    if (!seen || seen.secret || tab.status === "loading") return { outcome: "nothing" };
    const page = await pagesRuntime.readTab(tab, api);
    if (!page?.text || page.url !== seen.document.page.url) return { outcome: "nothing" };
    const current = await describeTab(tab, api);
    if (!current || current.secret || current.document.sender.document_id !== seen.document.sender.document_id) return { outcome: "nothing" };
    const body = {
      browser: browserName(), url: page.url, title: pagesRuntime.trimUtf8(String(page.title), 1_024),
      text: pagesRuntime.trimUtf8(page.text, MAX_PAGE_TEXT_BYTES), private: false,
    };
    const hash = await digest(JSON.stringify([body.url, body.title, body.text]));
    const { latticePageTexts: texts = [] } = await api.storage.session.get(["latticePageTexts"]);
    if (texts.includes(hash)) return { outcome: "nothing" };
    const answer = await pagesRuntime.localRequest(settings, PAGE_TEXT_PATH, body);
    if (["kept", "dropped", "nothing"].includes(answer.outcome)) {
      await api.storage.session.set({ latticePageTexts: [...texts, hash].slice(-200) });
    }
    return answer;
  }

  async function report() {
    const switches = await pageSwitches(api);
    if (!switches.check && !switches.collect) return {};
    const settings = await pagesRuntime.loadSettings(api);
    if (!await pagesRuntime.hasPortPermission(settings.port, api)) return {};
    const [tab] = await api.tabs.query({ active: true, lastFocusedWindow: true });
    if (!tab) return {};
    const seen = await describeTab(tab, api);
    const checked = switches.check ? await check(settings, tab, seen) : null;
    const collected = switches.collect ? await collect(settings, tab, seen) : null;
    return { checked, collected };
  }

  async function send() {
    if (running) {
      again = true;
      return running;
    }
    running = (async () => {
      let answer;
      do {
        again = false;
        answer = await report();
      } while (again);
      return answer;
    })();
    try {
      return await running;
    } finally {
      running = null;
    }
  }

  async function stop() {
    last = { key: "", at: 0, answer: null };
    const settings = await pagesRuntime.loadSettings(api);
    if (!await pagesRuntime.hasPortPermission(settings.port, api)) return;
    await pagesRuntime.localRequest(settings, PAGE_REPORT_PATH, { client: browserName(), on: false });
  }

  return { send, stop };
}

if (typeof module !== "undefined") {
  module.exports = { ALL_PAGES, MAX_PAGE_TEXT_BYTES, browserName, pageSwitches, isReadable, describeTab, createPageReporter };
}
