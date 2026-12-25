async function initializePopup() {
  const byId = (id) => document.getElementById(id);
  const port = byId("port");
  const token = byId("token");
  const send = byId("send");
  const save = byId("save");
  const status = byId("status");
  const question = byId("question");
  const ask = byId("ask");
  const answer = byId("answer");
  const grounding = byId("grounding");
  const sources = byId("sources");
  const approvals = byId("approvals");
  let settings = { port: DEFAULT_PORT, token: "", language: resolveLanguage(null, chrome.i18n.getUILanguage()) };
  let permissionPort;
  let refreshVersion = 0;

  function setStatus(message, kind = "") {
    status.textContent = message;
    status.className = `status ${kind}`;
  }

  function renderApprovals(payload) {
    approvals.textContent = approvalsView(payload, settings.language);
    approvals.hidden = !approvals.textContent;
    approvals.href = `http://127.0.0.1:${settings.port}/app#/review`;
  }

  function renderSources(payload) {
    sources.replaceChildren(...citedSources(payload).map((source) => {
      const item = document.createElement("details");
      const chip = document.createElement("summary");
      chip.textContent = source.title;
      item.appendChild(chip);
      if (source.excerpt) {
        const excerpt = document.createElement("p");
        excerpt.textContent = source.excerpt;
        item.appendChild(excerpt);
      }
      if (source.url) {
        const link = document.createElement("a");
        link.href = source.url;
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        link.textContent = t(settings.language, "ui.sourceLink");
        item.appendChild(link);
      }
      return item;
    }));
  }

  async function refreshStatus() {
    const version = ++refreshVersion;
    const connection = settings;
    if (!await hasPortPermission(connection.port)) {
      if (version === refreshVersion) {
        renderApprovals(null);
        setStatus(t(connection.language, "connection.permission"), "err");
      }
      return;
    }
    if (version === refreshVersion) permissionPort = connection.port;
    const features = await localRequest(connection, "/api/features").catch(() => null);
    if (version !== refreshVersion) return;
    const language = extractServerLanguage(features);
    if (language && language !== connection.language) {
      connection.language = language;
      hydrateLanguage(document, language);
      await chrome.storage.local.set({ latticeLanguage: language }).catch(() => {});
    }
    if (version !== refreshVersion) return;
    const data = await localRequest(connection, "/agent/approvals").catch(() => null);
    if (version === refreshVersion) renderApprovals(data);
  }

  async function saveConnection() {
    const chosen = normalizePort(port.value);
    const next = { port: chosen, token: settings.native && chosen === settings.port && !token.value ? settings.token : token.value.trim(), language: settings.language };
    const hadPermission = chosen === permissionPort;
    const granted = await requestPortPermission(chosen, hadPermission);
    if (!granted) throw new Error(t(settings.language, "connection.permission"));
    permissionPort = chosen;
    port.value = String(chosen);
    const changed = chosen !== settings.port || next.token !== settings.token;
    if (changed) {
      await chrome.storage.local.set({ latticePort: chosen, latticeToken: next.token });
      next.language = settings.language;
      settings = next;
    }
    if (changed || !hadPermission) {
      renderApprovals(null);
      void refreshStatus();
    }
    return settings;
  }

  save.addEventListener("click", async () => {
    save.disabled = true;
    try {
      await saveConnection();
      setStatus(t(settings.language, "ui.saved"), "ok");
    } catch (error) {
      setStatus(t(settings.language, "connection.failure", { message: error.message }), "err");
    } finally {
      save.disabled = false;
    }
  });

  send.addEventListener("click", async () => {
    send.disabled = true;
    const selectionOnly = byId("mode").value === "selection";
    const tags = byId("tags").value;
    setStatus(t(settings.language, "capture.busy"));
    try {
      const connection = await saveConnection();
      const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
      if (!tab) throw new Error(t(settings.language, "capture.noTab"));
      const page = await readTab(tab);
      const payload = capturePayload(page, selectionOnly, tags);
      if (!payload) throw new Error(t(settings.language, selectionOnly ? "capture.noSelection" : "capture.noContent"));
      if (!window.confirm(capturePreview(connection, page, payload, selectionOnly))) {
        setStatus(t(settings.language, "capture.cancelled"));
        return;
      }
      setStatus(t(settings.language, "capture.sending"));
      const data = await localRequest(connection, "/api/browser/ingest-current-tab", payload);
      setStatus(captureMessage(settings.language, data), data.status === "ok" ? "ok" : "err");
    } catch (error) {
      const message = error.name === "AbortError" ? t(settings.language, "capture.timeout") : error.message;
      setStatus(t(settings.language, "capture.failed", { message }), "err");
    } finally {
      send.disabled = false;
    }
  });

  ask.addEventListener("click", async () => {
    const message = question.value.trim();
    if (!message || ask.disabled) return;
    ask.disabled = true;
    setStatus("");
    answer.textContent = t(settings.language, "recall.busy");
    grounding.textContent = "";
    sources.replaceChildren();
    try {
      const connection = await saveConnection();
      const data = await localRequest(connection, "/chat", { message, source: "browser-extension", stream: false }, RECALL_TIMEOUT_MS);
      answer.textContent = String(data.response || "").trim() || t(settings.language, "recall.empty");
      const view = groundingView(data, settings.language);
      grounding.textContent = view.text;
      grounding.className = `badge is-${view.kind}`;
      renderSources(data);
    } catch (error) {
      answer.textContent = "";
      setStatus(t(settings.language, "recall.failed", { message: error.message }), "err");
    } finally {
      ask.disabled = false;
    }
  });

  const pageChoices = { latticeCheckPages: byId("checkPages"), latticeCollectPages: byId("collectPages") };

  function tellPages(answer) {
    const { language } = settings;
    if (answer?.failed) return setStatus(t(language, "pages.failed", { message: answer.failed }), "err");
    if (answer?.checked?.reason === "pack_is_off") return setStatus(t(language, "pages.packOff"), "err");
    if (["off", "excluded", "stopped", "unavailable"].includes(answer?.collected?.outcome)) return setStatus(t(language, "pages.collectOff"), "err");
    setStatus(t(language, "pages.on"), "ok");
  }

  async function choosePages(name, choice) {
    const wanted = choice.checked;
    choice.disabled = true;
    try {
      if (wanted && !await chrome.permissions.request(ALL_PAGES)) {
        choice.checked = false;
        return setStatus(t(settings.language, "pages.permission"), "err");
      }
      await chrome.storage.local.set({ [name]: wanted });
      if (wanted) return tellPages(await chrome.runtime.sendMessage({ lattice: "report-page" }));
      if (name === "latticeCheckPages") await chrome.runtime.sendMessage({ lattice: "stop-checking" });
      if (!Object.values(pageChoices).some((other) => other.checked)) await chrome.permissions.remove(ALL_PAGES).catch(() => {});
      setStatus(t(settings.language, "pages.off"));
    } catch (error) {
      choice.checked = false;
      await chrome.storage.local.set({ [name]: false }).catch(() => {});
      setStatus(t(settings.language, "pages.failed", { message: error.message }), "err");
    } finally {
      choice.disabled = false;
    }
  }

  for (const [name, choice] of Object.entries(pageChoices)) {
    choice.addEventListener("change", () => void choosePages(name, choice));
  }

  question.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      ask.click();
    }
  });
  port.addEventListener("input", () => {
    const chosen = normalizePort(port.value);
    void hasPortPermission(chosen).then((granted) => {
      if (normalizePort(port.value) === chosen) permissionPort = granted ? chosen : undefined;
    }).catch(() => {});
  });
  chrome.permissions.onRemoved?.addListener(() => {
    permissionPort = undefined;
    void refreshStatus().catch(() => {});
  });

  hydrateLanguage(document, settings.language);
  let loaded = false;
  try {
    settings = await loadSettings();
    loaded = true;
    port.value = String(settings.port);
    token.value = settings.native ? "" : settings.token;
    hydrateLanguage(document, settings.language);
    permissionPort = await hasPortPermission(settings.port) ? settings.port : undefined;
  } catch (error) {
    setStatus(t(settings.language, "connection.failure", { message: error.message }), "err");
  }
  save.disabled = send.disabled = ask.disabled = false;
  const switches = await pageSwitches().catch(() => ({ check: false, collect: false }));
  byId("checkPages").checked = switches.check;
  byId("collectPages").checked = switches.collect;
  byId("checkPages").disabled = byId("collectPages").disabled = false;
  if (location.search === "?ask=1") {
    byId("capture").hidden = byId("pages").hidden = true;
    question.focus();
  }
  if (loaded) await refreshStatus();
}

if (typeof document !== "undefined") {
  void initializePopup().catch(() => {});
}

if (typeof module !== "undefined") {
  module.exports = { initializePopup };
}
