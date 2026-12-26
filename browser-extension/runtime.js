
const DEFAULT_PORT = "";
const REQUEST_TIMEOUT_MS = 30_000;
const RECALL_TIMEOUT_MS = 120_000;


function normalizePort(value) {
  const parsed = Number(value);
  return Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535
    ? parsed
    : DEFAULT_PORT;
}

const runtimeI18n = typeof module === "undefined" ? { t, resolveLanguage, DEFAULT_LANGUAGE } : require("./i18n.js");

function groundingView(payload, language = runtimeI18n.DEFAULT_LANGUAGE) {
  const grounding =
    payload && typeof payload === "object" && payload.grounding && typeof payload.grounding === "object"
      ? payload.grounding
      : null;
  const status = grounding && typeof grounding.status === "string" ? grounding.status : "";
  if (status === "supported") {
    const cited = Array.isArray(grounding.cited)
      ? grounding.cited
          .map((entry) => (entry && typeof entry.title === "string" ? entry.title.trim() : ""))
          .filter(Boolean)
      : [];
    return {
      status,
      kind: "supported",
      text: cited.length
        ? runtimeI18n.t(language, "grounding.supportedWith", { sources: cited.slice(0, 3).join(", ") })
        : runtimeI18n.t(language, "grounding.supported"),
    };
  }
  if (status === "unsupported" || status === "no_context") {
    const reason = grounding && typeof grounding.reason === "string" ? grounding.reason.trim() : "";
    return {
      status,
      kind: "none",
      text: reason ? runtimeI18n.t(language, "grounding.noneWith", { reason }) : runtimeI18n.t(language, "grounding.none"),
    };
  }
  return { status: status || "unknown", kind: "unknown", text: runtimeI18n.t(language, "grounding.unknown") };
}

function approvalsView(payload, language = runtimeI18n.DEFAULT_LANGUAGE) {
  const count = pendingCount(payload);
  return count ? runtimeI18n.t(language, "approvals.pending", { count }) : "";
}

function pendingCount(payload) {
  const pending =
    payload && typeof payload === "object" && Array.isArray(payload.pending)
      ? payload.pending.filter((item) => item && typeof item === "object" && item.run_id)
      : [];
  return new Set(pending.map((item) => item.run_id)).size;
}

function buildTimeoutSignal(timeoutMs, callerSignal) {
  const controller = new AbortController();
  const onCallerAbort = () => controller.abort(callerSignal?.reason);
  if (callerSignal) {
    if (callerSignal.aborted) {
      controller.abort(callerSignal.reason);
    } else {
      callerSignal.addEventListener("abort", onCallerAbort, { once: true });
    }
  }
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const cleanup = () => {
    clearTimeout(timer);
    if (callerSignal) {
      callerSignal.removeEventListener("abort", onCallerAbort);
    }
  };
  return { signal: controller.signal, cleanup };
}

async function fetchWithTimeout(url, options, timeoutMs = REQUEST_TIMEOUT_MS, fetchImpl = fetch) {
  const { signal, cleanup } = buildTimeoutSignal(timeoutMs, options?.signal);
  try {
    return await fetchImpl(url, { ...(options || {}), signal });
  } finally {
    cleanup();
  }
}

async function fetchJsonWithTimeout(url, options, timeoutMs = REQUEST_TIMEOUT_MS, fetchImpl = fetch) {
  const { signal, cleanup } = buildTimeoutSignal(timeoutMs, options?.signal);
  try {
    const resp = await fetchImpl(url, { ...(options || {}), signal });
    if (!resp.ok) {
      let detail = "";
      try {
        detail = typeof resp.text === "function" ? await resp.text() : "";
      } catch {
        detail = "";
      }
      const err = new Error(detail ? `HTTP ${resp.status}: ${detail.slice(0, 200)}` : `HTTP ${resp.status}`);
      err.status = resp.status;
      throw err;
    }
    return await resp.json();
  } finally {
    cleanup();
  }
}

async function loadSettings(api = chrome) {
  const stored = await api.storage.local.get(["latticePort", "latticeLanguage", "latticeToken"]);
  const language = runtimeI18n.resolveLanguage(stored.latticeLanguage, api.i18n.getUILanguage());
  if (!stored.latticePort && api.runtime?.sendNativeMessage) {
    const host = await api.runtime.sendNativeMessage("ai.lattice.discovery", { action: "discover" }).catch(() => null);
    if (normalizePort(host?.port) && typeof host.token === "string" && host.token) {
      return { port: normalizePort(host.port), language, token: host.token, native: true };
    }
  }
  return {
    port: normalizePort(stored.latticePort),
    language,
    token: String(stored.latticeToken || "").trim(),
  };
}

function originPermission(port) {
  const isPortless = typeof navigator !== "undefined" && /\bFirefox\//.test(navigator.userAgent);
  return { origins: [isPortless ? "http://127.0.0.1/*" : `http://127.0.0.1:${port}/*`] };
}

async function hasPortPermission(port, api = chrome) {
  return !!normalizePort(port) && api.permissions.contains(originPermission(port));
}

function requestPortPermission(port, knownGranted, api = chrome) {
  if (!normalizePort(port)) return Promise.resolve(false);
  return knownGranted ? Promise.resolve(true) : api.permissions.request(originPermission(port));
}

async function localRequest(settings, path, body, timeoutMs = REQUEST_TIMEOUT_MS) {
  if (!await hasPortPermission(settings.port)) throw new Error(runtimeI18n.t(settings.language, "connection.permission"));
  const headers = { "X-Lattice-Language": settings.language };
  if (settings.token) headers.Authorization = `Bearer ${settings.token}`;
  const options = { credentials: "include", headers, redirect: "error", cache: "no-store" };
  if (body !== undefined) {
    headers["Content-Type"] = "application/json";
    options.method = "POST";
    options.body = JSON.stringify(body);
  }
  return fetchJsonWithTimeout(`http://127.0.0.1:${settings.port}${path}`, options, timeoutMs);
}

function trimUtf8(value, limit) {
  const bytes = new TextEncoder().encode(value);
  if (bytes.length <= limit) return value;
  return new TextDecoder().decode(bytes.subarray(0, limit), { stream: true });
}

async function readTab(tab, api = chrome) {
  if (!Number.isInteger(tab?.id)) return null;
  const [{ result } = {}] = await api.scripting.executeScript({
    target: { tabId: tab.id },
    files: ["capture-page.js"],
  });
  return result ?? null;
}

function capturePayload(page, selectionOnly, tagInput) {
  const text = String(selectionOnly ? page?.selected_text ?? "" : page?.text ?? "").trim();
  if (!text) return null;
  const tags = [...new Set(String(tagInput || "").split(",").map((tag) =>
    tag.trim().replace(/^#+/, "").replace(/[^\p{L}\p{N}_-]+/gu, "-").replace(/^-+|-+$/g, "").slice(0, 40)
  ).filter(Boolean))].slice(0, 10);
  const suffix = tags.length ? "\n\n" + tags.map((tag) => "#" + tag).join(" ") : "";
  const url = safeSourceUrl(page?.url);
  if (!url || url.length > 8192) return null;
  const title = trimUtf8(String(page.title || ""), 1_024);
  const captured_at = page.captured_at || new Date().toISOString();
  const overhead = new TextEncoder().encode(url + title + captured_at + suffix).length;
  const content = trimUtf8(text, Math.min(selectionOnly ? 200_000 : Infinity, 4 * 1024 * 1024 - overhead)) + suffix;
  return { url, title, captured_at, text: selectionOnly ? "" : content, selected_text: selectionOnly ? content : "" };
}

function capturePreview(settings, page, payload, selectionOnly) {
  const text = payload.selected_text || payload.text;
  const original = selectionOnly ? page.selected_text : page.text;
  const clipped = (selectionOnly ? page.selection_truncated : page.text_truncated) || text.length < original.trim().length;
  const label = runtimeI18n.t(settings.language, clipped ? "capture.clipped" : "capture.preview");
  return [label, "127.0.0.1:" + settings.port, payload.url, text.slice(0, 500) + (text.length > 500 ? "…" : "")].join("\n");
}

function captureMessage(language, data) {
  if (data.status === "ok") return runtimeI18n.t(language, data.duplicate ? "capture.duplicate" : "capture.added");
  return runtimeI18n.t(language, "capture.rejected", { detail: `${data.status} ${data.detail || ""}`.trim() });
}

function safeSourceUrl(value) {
  try {
    const url = new URL(value);
    return (url.protocol === "http:" || url.protocol === "https:") && !url.username && !url.password ? url.href : "";
  } catch {
    return "";
  }
}

function citedSources(payload) {
  const cited = payload?.grounding?.cited;
  if (!Array.isArray(cited)) return [];
  const trace = payload.trace?.trace ?? payload.trace;
  const nodes = Array.isArray(trace?.graph_nodes) ? trace.graph_nodes : [];
  const files = Array.isArray(trace?.source_files) ? trace.source_files : [];
  return cited.flatMap((source) => {
    const id = typeof source?.id === "string" ? source.id : "";
    const node = id ? nodes.find((entry) => (entry?.id || entry?.node_id) === id) : undefined;
    const file = id ? files.find((entry) => (entry?.node_id || entry?.source) === id) : undefined;
    const title = typeof source?.title === "string" && source.title.trim() || id;
    if (!title) return [];
    const url = [source.url, node?.source_uri, node?.metadata?.source_uri, node?.metadata?.url, file?.source, id].map(safeSourceUrl).find(Boolean) || "";
    const excerpt = [source.excerpt, node?.summary, file?.source, id].find((value) => typeof value === "string" && value.trim()) || "";
    return [{ title, url, excerpt }];
  });
}

if (typeof module !== "undefined") {
  module.exports = {
    DEFAULT_PORT, REQUEST_TIMEOUT_MS, RECALL_TIMEOUT_MS, approvalsView, fetchJsonWithTimeout,
    fetchWithTimeout, groundingView, normalizePort, pendingCount, loadSettings, hasPortPermission,
    requestPortPermission, localRequest, trimUtf8, readTab, capturePayload, captureMessage, citedSources,
  };
}
