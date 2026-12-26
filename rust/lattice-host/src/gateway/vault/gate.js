const KOREAN = (navigator.language || "").toLowerCase().startsWith("ko");
const TEXT = KOREAN
  ? {
      title: "데이터 폴더가 잠겨 있어요",
      working: "암호화된 데이터 폴더를 여는 중이에요",
      wait: "파일을 옮기는 동안에는 시간이 걸릴 수 있어요. 도중에 꺼져도 자료는 그대로 남아요.",
      locked: "이 컴퓨터에 저장된 키로 열 수 없었어요. 복구 코드를 넣으면 이 컴퓨터에서 다시 열려요.",
      label: "복구 코드",
      hint: "네 글자씩 여덟 묶음이에요. 대소문자와 줄표는 상관없어요.",
      submit: "열기",
      passkey: "보안 키로 열기",
      wrong: "이 데이터 폴더를 여는 코드가 아니에요.",
      failed: "열지 못했어요.",
      cancelled: "보안 키를 쓰지 못했어요. 복구 코드로도 열 수 있어요.",
      why: "자세한 이유",
      ready: "열렸어요. 앱을 시작하는 중이에요.",
    }
  : {
      title: "Your data folder is locked",
      working: "Opening your encrypted data folder",
      wait: "This can take a while when files are being moved. Your data stays whole if it is interrupted.",
      locked: "The key saved on this computer did not open it. Enter your recovery code to open it here again.",
      label: "Recovery code",
      hint: "Eight groups of four characters. Case and dashes do not matter.",
      submit: "Open",
      passkey: "Use a security key",
      wrong: "This code does not open this data folder.",
      failed: "It could not be opened.",
      cancelled: "The security key was not used. The recovery code works too.",
      why: "Details",
      ready: "It is open. Starting the app.",
    };

const at = (id) => document.getElementById(id);
const say = (id, text) => { if (at(id).textContent !== text) at(id).textContent = text; };
let ways = [];
let busy = false;

function fromBase64(text) {
  const plain = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(plain, (letter) => letter.charCodeAt(0));
}

function toBase64(bytes) {
  return btoa(String.fromCharCode(...new Uint8Array(bytes)))
    .replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function show(door) {
  const locked = door.state === "locked";
  say("title", locked ? TEXT.title : TEXT.working);
  say("lead", locked ? TEXT.locked : TEXT.wait);
  const first = locked && at("form").hidden;
  at("form").hidden = !(locked && door.recovery);
  ways = (door.passkeys || []).filter((way) => way.rp_id === location.hostname);
  at("passkey").hidden = !(locked && ways.length > 0 && window.PublicKeyCredential);
  at("more").hidden = !locked;
  say("reason", locked ? door.detail : "");
  if (first && door.recovery) at("code").focus();
}

async function look() {
  try {
    const answer = await fetch("/vault/door", { cache: "no-store" });
    if (answer.ok) {
      show(await answer.json());
    } else {
      say("title", TEXT.ready);
      location.replace("/app");
      return;
    }
  } catch {
    say("lead", TEXT.ready);
  }
  setTimeout(look, 1000);
}

async function open(given) {
  busy = true;
  at("submit").disabled = at("passkey").disabled = true;
  say("error", "");
  try {
    const answer = await fetch("/vault/door/open", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(given),
    });
    if (answer.ok) {
      at("code").value = "";
      show({ state: "working" });
    } else {
      say("error", answer.status === 422 ? TEXT.wrong : TEXT.failed);
    }
  } catch {
    say("error", TEXT.failed);
  }
  busy = false;
  at("submit").disabled = at("passkey").disabled = false;
}

async function usePasskey() {
  say("error", "");
  try {
    const salts = Object.fromEntries(ways.map((way) => [way.id, { first: fromBase64(way.salt) }]));
    const credential = await navigator.credentials.get({
      publicKey: {
        challenge: crypto.getRandomValues(new Uint8Array(32)),
        rpId: location.hostname,
        userVerification: "required",
        allowCredentials: ways.map((way) => ({ type: "public-key", id: fromBase64(way.id) })),
        extensions: { prf: { evalByCredential: salts } },
      },
    });
    const secret = credential.getClientExtensionResults().prf?.results?.first;
    if (!secret) throw new Error("no secret");
    await open({ with: "passkey", id: credential.id, secret: toBase64(secret) });
  } catch {
    say("error", TEXT.cancelled);
  }
}

document.documentElement.lang = KOREAN ? "ko" : "en";
for (const id of ["label", "hint", "submit", "passkey", "why"]) say(id, TEXT[id]);
at("form").addEventListener("submit", (event) => {
  event.preventDefault();
  if (!busy) void open({ with: "code", code: at("code").value });
});
at("passkey").addEventListener("click", () => { if (!busy) void usePasskey(); });
void look();
