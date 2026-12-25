"use strict";

const WORDS = {
  en: {
    title: "Use this computer as the second one",
    open: "Open Lattice on this computer and choose “One model on two computers”.",
    model: "Choose “Help the other computer” and the same model as on the first computer.",
    paste: "Paste the address below and start.",
    address: "Address",
    copy: "Copy the address",
    copied: "Copied.",
    by_hand: "The address is selected. Copy it by hand.",
    missing: "The address is not complete. Open it again from the first computer.",
  },
  ko: {
    title: "이 컴퓨터를 두 번째 컴퓨터로 쓰기",
    open: "이 컴퓨터에서 Lattice를 열고 ‘두 컴퓨터로 모델 하나 돌리기’를 고르세요.",
    model: "‘다른 컴퓨터 돕기’를 고르고 첫 번째 컴퓨터와 같은 모델을 넣으세요.",
    paste: "아래 주소를 붙여 넣고 시작하세요.",
    address: "주소",
    copy: "주소 복사",
    copied: "복사했습니다.",
    by_hand: "주소를 골라 두었습니다. 직접 복사해 주세요.",
    missing: "주소가 다 들어 있지 않습니다. 첫 번째 컴퓨터에서 다시 열어 주세요.",
  },
};

const language = navigator.language.startsWith("ko") ? "ko" : "en";
const words = WORDS[language];
const at = (id) => document.getElementById(id);

function start() {
  document.documentElement.lang = language;
  document.title = words.title;
  for (const place of document.querySelectorAll("[data-text]")) place.textContent = words[place.dataset.text];
  const parts = new URLSearchParams(location.hash.slice(1));
  const whole = /^[0-9a-f]{64}$/.test(parts.get("box") ?? "") && (parts.get("secret") ?? "").length === 43;
  at("copy").disabled = !whole;
  at("state").textContent = whole ? "" : words.missing;
  at("address").value = whole ? location.href : "";
}

at("copy").addEventListener("click", async () => {
  const address = at("address");
  address.select();
  try {
    await navigator.clipboard.writeText(address.value);
    at("state").textContent = words.copied;
  } catch {
    at("state").textContent = words.by_hand;
  }
});
addEventListener("hashchange", start);
start();
