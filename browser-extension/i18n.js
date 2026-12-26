const COPY = {
  ko: {
    "ui.title": "Lattice AI · Brain에 저장",
    "ui.heading": "Lattice AI 브레인",
    "ui.subtitle": "페이지를 저장하고 기억에서 찾아보세요.",
    "ui.port": "로컬 실행 포트",
    "ui.token": "인증 토큰 (선택)",
    "ui.save": "연결 설정 저장",
    "ui.saved": "연결 설정을 저장했습니다.",
    "ui.selection": "선택 영역만",
    "ui.page": "전체 페이지",
    "ui.tags": "태그",
    "ui.tagPlaceholder": "연구, 회의록",
    "ui.capture": "Brain에 저장",
    "ui.question": "Brain에게 묻기",
    "ui.questionPlaceholder": "예산에 대해 무엇을 저장했나요?",
    "ui.ask": "질문하기",
    "ui.local": "이 기기의 Lattice AI에 연결합니다.",
    "ui.sourceLink": "출처 열기",
    "ui.sourceDetails": "출처 정보",
    "capture.noSelection": "페이지에서 먼저 텍스트를 선택해 주세요.",
    "connection.permission": "계속하려면 이 로컬 포트에 대한 접근을 허용해 주세요.",
    "connection.failure": "연결 설정을 저장할 수 없습니다: {message}",
    "menu.page": "Lattice Brain에 페이지 저장",
    "menu.selection": "Lattice Brain에 선택 영역 저장",
    "menu.ask": "Lattice Brain에게 묻기",
    "capture.busy": "페이지를 읽는 중…",
    "capture.preview": "이 내용을 저장할까요?",
    "capture.clipped": "길이 제한으로 일부만 저장됩니다. 계속할까요?",
    "capture.cancelled": "전송 취소됨",
    "capture.sending": "로컬 Lattice AI로 보내는 중…",
    "capture.duplicate": "이미 기억에 있습니다 ✓",
    "capture.added": "기억에 추가했습니다 ✓",
    "capture.rejected": "추가하지 못했습니다: {detail}",
    "capture.noTab": "열려 있는 탭을 찾지 못했습니다.",
    "capture.noContent": "이 페이지에서 읽을 수 있는 내용을 찾지 못했습니다.",
    "capture.failed": "실패: {message} · Lattice AI가 켜져 있고 로그인되어 있는지 확인해 주세요.",
    "capture.timeout": "로컬 Lattice AI 요청이 30초 안에 끝나지 않았습니다",
    "recall.busy": "Brain에게 묻는 중…",
    "recall.empty": "(빈 응답)",
    "recall.failed": "회상 실패: {message} · Lattice AI가 켜져 있고 로그인되어 있는지 확인해 주세요.",
    "grounding.supported": "근거 있음",
    "grounding.supportedWith": "근거 있음 — {sources}",
    "grounding.none": "근거 없음",
    "grounding.noneWith": "근거 없음 — {reason}",
    "grounding.unknown": "근거 확인 불가",
    "approvals.pending": "⏳ 승인 대기 중인 실행 {count}건 — 웹 앱에서 승인하세요",
    "pages.check": "열린 페이지를 확인하기 전에는 Lattice가 입력하지 못하게 하기",
    "pages.collect": "보고 있는 페이지의 글을 이 기기의 하루 기록에 남기기",
    "pages.about": "둘 다 처음에는 꺼져 있고, 켜면 모든 사이트를 읽도록 허용할지 브라우저가 묻습니다. 시크릿 창과 비밀번호 칸이 있는 페이지의 글은 읽지 않습니다.",
    "pages.permission": "사이트 읽기를 허용하지 않아 켜지 않았습니다.",
    "pages.packOff": "켰습니다. Lattice 라이브러리에서 편집기·브라우저 연결 팩을 켜면 확인을 시작합니다.",
    "pages.collectOff": "켰습니다. Lattice에서 관찰과 브라우저 항목을 켜면 글을 남기기 시작합니다.",
    "pages.on": "켰습니다.",
    "pages.off": "껐습니다.",
    "pages.failed": "적용하지 못했습니다: {message}",
  },
  en: {
    "ui.title": "Lattice AI · Brain Capture",
    "ui.heading": "Lattice AI",
    "ui.subtitle": "Capture pages and recall saved knowledge.",
    "ui.port": "Local runtime port",
    "ui.token": "Bearer token (optional)",
    "ui.save": "Save connection",
    "ui.saved": "Connection saved.",
    "ui.selection": "Selection only",
    "ui.page": "Full page",
    "ui.tags": "Tags",
    "ui.tagPlaceholder": "research, meeting-notes",
    "ui.capture": "Save to Brain",
    "ui.question": "Ask your Brain",
    "ui.questionPlaceholder": "What did I save about the budget?",
    "ui.ask": "Ask",
    "ui.local": "Connects to Lattice AI on this device.",
    "ui.sourceLink": "Open source",
    "ui.sourceDetails": "Source details",
    "capture.noSelection": "Select text on the page first.",
    "connection.permission": "Allow access to this local port to continue.",
    "connection.failure": "Could not save connection: {message}",
    "menu.page": "Save page to Lattice Brain",
    "menu.selection": "Save selection to Lattice Brain",
    "menu.ask": "Ask Lattice Brain",
    "capture.busy": "Reading this page…",
    "capture.preview": "Save this content?",
    "capture.clipped": "Only part of the text fits. Save the shortened capture?",
    "capture.cancelled": "Capture cancelled",
    "capture.sending": "Sending to local Lattice AI…",
    "capture.duplicate": "Already in your memory ✓",
    "capture.added": "Added to your memory ✓",
    "capture.rejected": "Not added: {detail}",
    "capture.noTab": "No active tab to capture.",
    "capture.noContent": "This page returned no readable content.",
    "capture.failed": "Failed: {message} · Is Lattice AI running locally, and are you signed in?",
    "capture.timeout": "The local Lattice AI request timed out after 30 seconds",
    "recall.busy": "Asking your Brain…",
    "recall.empty": "(empty response)",
    "recall.failed": "Recall failed: {message} · Is Lattice AI running locally, and are you signed in?",
    "grounding.supported": "Grounded",
    "grounding.supportedWith": "Grounded — {sources}",
    "grounding.none": "Not grounded",
    "grounding.noneWith": "Not grounded — {reason}",
    "grounding.unknown": "Grounding unknown",
    "approvals.pending": "⏳ {count} run(s) waiting for approval — approve them in the web app",
    "pages.check": "Let Lattice type into a page only after checking it",
    "pages.collect": "Keep the text of the page I look at in this device's day record",
    "pages.about": "Both start switched off. Turning one on makes the browser ask for access to all sites. The text of private windows and of pages with a password field is never read.",
    "pages.permission": "Not switched on, because access to sites was not allowed.",
    "pages.packOff": "Switched on. Checks start when the editor and browser connector pack is on in the Lattice Library.",
    "pages.collectOff": "Switched on. Text is kept once observation and its browser item are on in Lattice.",
    "pages.on": "Switched on.",
    "pages.off": "Switched off.",
    "pages.failed": "Could not apply this: {message}",
  },
};

const DEFAULT_LANGUAGE = "ko";

function normalizeLanguage(value) {
  const tag = String(value || "").trim().toLowerCase().replace(/_/g, "-");
  if (!tag) return null;
  const base = tag.split("-")[0];
  return Object.prototype.hasOwnProperty.call(COPY, base) ? base : null;
}

function resolveLanguage(stored, uiLanguage) {
  return (
    normalizeLanguage(stored)
    || normalizeLanguage(uiLanguage)
    || DEFAULT_LANGUAGE
  );
}

function extractServerLanguage(payload) {
  if (!payload || typeof payload !== "object") return null;
  if (typeof payload.language === "string") {
    const direct = normalizeLanguage(payload.language);
    if (direct) return direct;
  }
  const features = Array.isArray(payload.features) ? payload.features : [];
  for (const item of features) {
    if (item && (item.id === "language" || item.id === "ui_language")) {
      const candidate = normalizeLanguage(item.current || item.default);
      if (candidate) return candidate;
    }
  }
  return null;
}

function t(language, key, params) {
  const table = COPY[language] || COPY[DEFAULT_LANGUAGE];
  let text = table[key] || COPY[DEFAULT_LANGUAGE][key] || key;
  for (const [name, value] of Object.entries(params || {})) {
    text = text.split("{" + name + "}").join(String(value));
  }
  return text;
}

function hydrateLanguage(document, language) {
  document.documentElement.lang = language;
  document.querySelectorAll("[data-i18n]").forEach((element) => {
    const value = t(language, element.dataset.i18n);
    if (element.dataset.i18nAttribute) element.setAttribute(element.dataset.i18nAttribute, value);
    else element.textContent = value;
  });
}

if (typeof module !== "undefined") {
  module.exports = { COPY, DEFAULT_LANGUAGE, extractServerLanguage, normalizeLanguage, resolveLanguage, t, hydrateLanguage };
}
