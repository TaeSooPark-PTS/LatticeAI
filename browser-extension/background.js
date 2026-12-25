if (typeof importScripts === "function") importScripts("i18n.js", "runtime.js", "pages.js");

const approvalAlarm = "lattice-approvals";
const feedbackAlarm = "lattice-capture-feedback";
const menuItems = [
  ["save-page", "menu.page", ["page"]],
  ["save-selection", "menu.selection", ["selection"]],
  ["ask-brain", "menu.ask", ["page", "selection"]],
];
let badgeVersion = 0;
const pages = createPageReporter();

async function refreshBadge() {
  const version = ++badgeVersion;
  let count = 0;
  try {
    const settings = await loadSettings();
    if (await hasPortPermission(settings.port)) {
      count = pendingCount(await localRequest(settings, "/agent/approvals"));
    }
  } catch {
    count = 0;
  }
  if (version !== badgeVersion) return;
  await chrome.action.setBadgeText({ text: count > 99 ? "99+" : String(count || "") });
  if (version !== badgeVersion) return;
  await chrome.action.setBadgeBackgroundColor({ color: "#765514" });
  await chrome.action.setTitle({ title: "Lattice AI" });
}

async function initializeMenus() {
  const settings = await loadSettings();
  await chrome.contextMenus.removeAll();
  for (const [id, key, contexts] of menuItems) {
    chrome.contextMenus.create({
      id, title: t(settings.language, key), contexts,
      documentUrlPatterns: ["http://*/*", "https://*/*"],
    }, () => { void chrome.runtime.lastError; });
  }
}

async function ensureApprovalAlarm() {
  if (!await chrome.alarms.get(approvalAlarm)) {
    await chrome.alarms.create(approvalAlarm, { periodInMinutes: 1 });
  }
}

async function showCaptureFeedback(message, success) {
  ++badgeVersion;
  await chrome.action.setBadgeBackgroundColor({ color: success ? "#187544" : "#A52B37" });
  await chrome.action.setBadgeText({ text: success ? "✓" : "!" });
  await chrome.action.setTitle({ title: message });
  await chrome.alarms.create(feedbackAlarm, { delayInMinutes: 0.5 });
}

async function captureFromMenu(tab, info) {
  const settings = await loadSettings();
  const { language } = settings;
  try {
    if (!await hasPortPermission(settings.port)) throw new Error(t(language, "connection.permission"));
    const selectionOnly = info?.menuItemId === "save-selection";
    const page = selectionOnly
      ? { url: info.frameUrl || info.pageUrl, title: tab?.title, selected_text: info.selectionText }
      : await readTab(tab);
    const payload = capturePayload(page, selectionOnly);
    if (!payload) throw new Error(t(language, selectionOnly ? "capture.noSelection" : "capture.noContent"));
    const [preview] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      func: (message) => window.confirm(message),
      args: [capturePreview(settings, page, payload, selectionOnly)],
    });
    if (preview?.result !== true) return showCaptureFeedback(t(language, "capture.cancelled"), false);
    const result = await localRequest(settings, "/api/browser/ingest-current-tab", payload);
    await showCaptureFeedback(captureMessage(language, result), result.status === "ok");
  } catch (error) {
    await showCaptureFeedback(t(language, "capture.failed", { message: error.message }), false);
  }
}

async function openAsk(tab) {
  await chrome.tabs.create({
    url: chrome.runtime.getURL("popup.html?ask=1"),
    ...(Number.isInteger(tab?.id) ? { openerTabId: tab.id } : {}),
  });
}

function handleMenu(info, tab) {
  if (info.menuItemId === "ask-brain") return openAsk(tab);
  if (info.menuItemId === "save-page" || info.menuItemId === "save-selection") return captureFromMenu(tab, info);
}

function handleCommand(command, tab) {
  if (command === "save-page") return captureFromMenu(tab);
  if (command === "ask-brain") return openAsk(tab);
}

function handleAlarm({ name }) {
  if (name === approvalAlarm) void pages.send().catch(() => {});
  if (name === approvalAlarm || name === feedbackAlarm) return refreshBadge();
}

function background(task) {
  return (...args) => Promise.resolve(task(...args)).catch(() => {});
}

chrome.runtime.onInstalled.addListener(background(async () => {
  await chrome.storage.local.setAccessLevel?.({ accessLevel: "TRUSTED_CONTEXTS" });
  await initializeMenus();
  await refreshBadge();
}));
chrome.runtime.onStartup.addListener(background(refreshBadge));
chrome.alarms.onAlarm.addListener(background(handleAlarm));
chrome.contextMenus.onClicked.addListener(background(handleMenu));
chrome.commands.onCommand.addListener(background(handleCommand));
chrome.storage.onChanged.addListener(background(async (changes, area) => {
  if (area !== "local") return;
  if (changes.latticeLanguage) await initializeMenus();
  if (changes.latticePort || changes.latticeToken) await refreshBadge();
}));
chrome.tabs.onActivated?.addListener(background(() => pages.send()));
chrome.tabs.onUpdated?.addListener(background((_id, change, tab) => {
  if (tab.active && (change.status === "complete" || change.title || change.url)) return pages.send();
}));
chrome.windows?.onFocusChanged.addListener(background((window) => {
  if (window !== chrome.windows.WINDOW_ID_NONE) return pages.send();
}));

async function answerMessage(message, sender) {
  if (message?.lattice === "page-changed") {
    const { check, collect } = await pageSwitches();
    if (!check && !collect) return { stop: true };
    if (sender.tab?.active) void pages.send().catch(() => {});
    return {};
  }
  if (sender.url !== chrome.runtime.getURL("popup.html")) return null;
  if (message?.lattice === "report-page") return pages.send();
  if (message?.lattice === "stop-checking") return pages.stop();
  return null;
}

chrome.runtime.onMessage?.addListener((message, sender, respond) => {
  if (sender.id !== chrome.runtime.id) return false;
  answerMessage(message, sender).then((answer) => respond(answer ?? null), (error) => respond({ failed: error.message }));
  return true;
});
chrome.permissions.onRemoved.addListener(background(async () => {
  await refreshBadge();
  if (await chrome.permissions.contains(ALL_PAGES)) return;
  const { latticeCheckPages } = await chrome.storage.local.get(["latticeCheckPages"]);
  await chrome.storage.local.set({ latticeCheckPages: false, latticeCollectPages: false });
  if (latticeCheckPages) await pages.stop();
}));
chrome.permissions.onAdded?.addListener(background(refreshBadge));
void ensureApprovalAlarm().catch(() => {});
