"use strict";

const MOST_MEMO = 20 * 1024 * 1024;
const MOST_BATCH = 24 * 1024 * 1024;
const WORDS = {
  en: {
    title: "Memos for my computer",
    pairHint: "Scan the code that your computer shows, or paste its address here.",
    code: "Address from the code",
    pair: "Pair with a fingerprint, face or screen lock",
    note: "Note",
    keep: "Keep",
    speak: "Record",
    stop: "Stop and keep",
    photo: "Photo",
    closed: "Sealed right away. This phone cannot open them again, only your computer can.",
    waiting: (count) => `Waiting: ${count}`,
    send: (count) => `Send ${count} to the computer`,
    drop: "Delete",
    text: "Note", voice: "Recording", image: "Photo",
    ready: "Works without a connection. Send when you are at home and the page is open on the computer.",
    sent: (count) => `Sent: ${count}`,
    kept: "Kept.",
    paired: "Paired. Take the first delivery on the computer to finish.",
    errors: {
      unsafe: "This page needs a secure connection and a phone with a fingerprint, face or screen lock.",
      code: "This is not a code from your computer.",
      away: "The computer cannot be reached. Everything stays here.",
      closed: "The computer no longer takes memos from this phone. Pair it again.",
      full: "The computer has not taken the earlier memos yet. Try again later.",
      large: "This is larger than 20 MiB.",
      kind: "This kind of file cannot be sent.",
      owner: "Not confirmed. Everything stays here.",
      microphone: "The microphone is not available.",
      other: "That did not work. Everything stays here.",
    },
  },
  ko: {
    title: "컴퓨터로 보낼 메모",
    pairHint: "컴퓨터에 나온 코드를 찍거나, 그 주소를 여기에 붙여 넣으세요.",
    code: "코드의 주소",
    pair: "지문, 얼굴 또는 화면 잠금으로 연결",
    note: "메모",
    keep: "담기",
    speak: "녹음",
    stop: "멈추고 담기",
    photo: "사진",
    closed: "담는 즉시 암호화돼요. 이 휴대폰에서는 다시 열 수 없고, 내 컴퓨터에서만 열려요.",
    waiting: (count) => `기다리는 메모 ${count}개`,
    send: (count) => `컴퓨터로 ${count}개 보내기`,
    drop: "삭제",
    text: "글", voice: "녹음", image: "사진",
    ready: "연결 없이도 쓸 수 있어요. 집에서 컴퓨터에 이 화면을 열어 두었을 때 보내세요.",
    sent: (count) => `${count}개를 보냈어요.`,
    kept: "담았어요.",
    paired: "연결했어요. 컴퓨터에서 첫 전송을 받으면 끝나요.",
    errors: {
      unsafe: "보안 연결과, 지문·얼굴·화면 잠금이 있는 휴대폰이 필요해요.",
      code: "내 컴퓨터에서 만든 코드가 아니에요.",
      away: "컴퓨터에 닿지 않아요. 메모는 여기 그대로 있어요.",
      closed: "컴퓨터가 이 휴대폰의 메모를 더는 받지 않아요. 다시 연결해 주세요.",
      full: "컴퓨터가 앞의 메모를 아직 받지 않았어요. 나중에 다시 보내세요.",
      large: "20MiB보다 커요.",
      kind: "보낼 수 없는 종류의 파일이에요.",
      owner: "확인하지 않았어요. 메모는 여기 그대로 있어요.",
      microphone: "마이크를 쓸 수 없어요.",
      other: "잘 되지 않았어요. 메모는 여기 그대로 있어요.",
    },
  },
};
const language = navigator.language.startsWith("ko") ? "ko" : "en";
const words = WORDS[language];
const at = (id) => document.getElementById(id);

class Problem extends Error {}

const settled = (request) => new Promise((resolve, reject) => {
  request.onsuccess = () => resolve(request.result);
  request.onerror = () => reject(request.error);
});

const opened = (() => {
  const request = indexedDB.open("lattice-memos", 1);
  request.onupgradeneeded = () => {
    request.result.createObjectStore("phone");
    request.result.createObjectStore("waiting", { keyPath: "id", autoIncrement: true });
  };
  return settled(request);
})();

async function change(names, work) {
  const transaction = (await opened).transaction(names, "readwrite", { durability: "strict" });
  const done = new Promise((resolve, reject) => {
    transaction.oncomplete = resolve;
    transaction.onabort = () => reject(transaction.error);
  });
  work(...names.map((name) => transaction.objectStore(name)));
  await done;
}

const look = async (name, work) => settled(work((await opened).transaction(name).objectStore(name)));
const known = () => look("phone", (phone) => phone.get("own"));
const waiting = () => look("waiting", (all) => all.getAll());

function read(address) {
  const parts = new URLSearchParams(address.split("#")[1] ?? "");
  const code = Object.fromEntries(["box", "device", "key", "secret"].map((name) => [name, parts.get(name) ?? ""]));
  const right = /^[0-9a-f]{64}$/.test(code.box) && /^[0-9a-f]{16}$/.test(code.device) && code.key && code.secret;
  return right ? code : null;
}

async function pair() {
  const code = read(at("code").value);
  if (!code) throw new Problem("code");
  const made = await navigator.credentials.create({
    publicKey: {
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      rp: { id: location.hostname, name: words.title },
      user: { id: utf8(code.device), name: words.title, displayName: words.title },
      pubKeyCredParams: [{ type: "public-key", alg: -7 }],
      authenticatorSelection: { authenticatorAttachment: "platform", userVerification: "required", residentKey: "discouraged" },
      attestation: "none",
    },
  });
  const point = new Uint8Array(made.response.getPublicKey()).slice(-65);
  const hello = { secret: base64(plain(code.secret)), key: base64(point), host: location.hostname };
  const computer = plain(code.key);
  const sealed = await seal(computer, utf8(JSON.stringify(hello)), HELLO, code.device);
  const own = { box: code.box, device: code.device, computer, lock: made.rawId, number: 0 };
  const outbox = [{ body: framed({ kind: "hello", device: code.device }, sealed), memos: [] }];
  await change(["phone", "waiting"], (phone, all) => {
    phone.put(own, "own");
    phone.put(outbox, "outbox");
    all.clear();
  });
  history.replaceState(null, "", location.pathname);
  await navigator.storage?.persist?.();
  await deliver();
  say(words.paired);
}

async function keep(kind, media_type, content) {
  if (content.byteLength > MOST_MEMO) throw new Problem("large");
  const { computer, device } = await known();
  const made = Date.now();
  const sealed = await seal(computer, framed({ kind, media_type, made_ms: made }, content), MEMO, device);
  await change(["waiting"], (all) => all.add({ kind, made, sealed }));
  say(words.kept);
}

async function deliver() {
  const { box } = await known();
  for (;;) {
    const outbox = (await look("phone", (phone) => phone.get("outbox"))) ?? [];
    if (!outbox.length) return;
    const [first, ...rest] = outbox;
    const answer = await fetch(`/box/${box}`, { method: "POST", body: first.body }).catch(() => null);
    if (!answer || answer.status === 410 || answer.status >= 500 && answer.status !== 507) throw new Problem("away");
    if (answer.status === 507) throw new Problem("full");
    if (!answer.ok) throw new Problem("closed");
    await change(["phone", "waiting"], (phone, all) => {
      phone.put(rest, "outbox");
      for (const id of first.memos) all.delete(id);
    });
  }
}

async function release(own, memos) {
  const count = own.number + 1;
  const sealed = memos.map((memo) => memo.sealed);
  const { response } = await navigator.credentials.get({
    publicKey: {
      challenge: await challengeOf(own.device, count, sealed),
      rpId: location.hostname,
      allowCredentials: [{ type: "public-key", id: own.lock, transports: ["internal"] }],
      userVerification: "required",
    },
  });
  const proof = { client: base64(response.clientDataJSON), authenticator: base64(response.authenticatorData), signature: base64(response.signature) };
  const head = { kind: "batch", device: own.device, number: count, sizes: sealed.map((one) => one.byteLength), proof };
  const batch = { body: framed(head, ...sealed), memos: memos.map((memo) => memo.id) };
  await change(["phone"], (phone) => {
    phone.put({ ...own, number: count }, "own");
    phone.put([batch], "outbox");
  });
}

async function send() {
  await deliver();
  let sent = 0;
  for (;;) {
    const batch = [];
    let size = 0;
    for (const memo of await waiting()) {
      size += memo.sealed.byteLength;
      if (batch.length && (size > MOST_BATCH || batch.length === 200)) break;
      batch.push(memo);
    }
    if (!batch.length) return say(words.sent(sent));
    await release(await known(), batch);
    await deliver();
    sent += batch.length;
  }
}

let recording = null;

async function speak() {
  if (recording) return recording.stop();
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true }).catch(() => null);
  if (!stream) throw new Problem("microphone");
  const recorder = new MediaRecorder(stream, { audioBitsPerSecond: 48_000 });
  const parts = [];
  recorder.ondataavailable = (event) => parts.push(event.data);
  recorder.onstop = () => {
    for (const track of stream.getTracks()) track.stop();
    recording = null;
    act(async () => keep("voice", recorder.mimeType, await new Blob(parts).arrayBuffer()));
  };
  recorder.start(1000);
  recording = recorder;
}

function say(text) {
  at("state").textContent = text;
}

async function show() {
  const own = await known();
  const memos = await waiting();
  const outbox = (await look("phone", (phone) => phone.get("outbox"))) ?? [];
  at("pairing").hidden = Boolean(own) && !at("code").value;
  at("making").hidden = !own;
  at("speak").textContent = recording ? words.stop : words.speak;
  at("speak").setAttribute("aria-pressed", String(Boolean(recording)));
  at("count").textContent = words.waiting(memos.length);
  at("send").textContent = words.send(memos.length);
  at("send").disabled = !memos.length && !outbox.length;
  const released = new Set(outbox.flatMap((one) => one.memos));
  at("waiting").replaceChildren(...memos.toReversed().map((memo) => {
    const line = document.createElement("li");
    const name = document.createElement("span");
    const kind = memo.kind === "photo" ? words.image : words[memo.kind];
    name.textContent = `${kind} · ${new Date(memo.made).toLocaleString(language)} · ${Math.ceil(memo.sealed.byteLength / 1024)} KiB`;
    line.append(name);
    if (!released.has(memo.id)) {
      const drop = document.createElement("button");
      drop.type = "button";
      drop.textContent = words.drop;
      drop.setAttribute("aria-label", `${words.drop}: ${name.textContent}`);
      drop.onclick = () => act(() => change(["waiting"], (all) => all.delete(memo.id)));
      line.append(drop);
    }
    return line;
  }));
}

let busy = Promise.resolve();

function act(work) {
  busy = busy.then(async () => {
    at("problem").textContent = "";
    try {
      await work();
    } catch (error) {
      say("");
      const refused = error?.name === "NotAllowedError" ? "owner" : "other";
      at("problem").textContent = words.errors[error instanceof Problem ? error.message : refused];
    }
    await show();
  });
  return busy;
}

function start() {
  document.documentElement.lang = language;
  document.title = words.title;
  for (const element of document.querySelectorAll("[data-text]")) element.textContent = words[element.dataset.text];
  if (!window.isSecureContext || !window.PublicKeyCredential) {
    at("problem").textContent = words.errors.unsafe;
    return;
  }
  navigator.serviceWorker?.register("sw.js", { scope: "./" }).catch(() => undefined);
  if (read(location.href)) at("code").value = location.href;
  at("pair").onclick = () => act(async () => {
    await pair();
    at("code").value = "";
  });
  at("keep").onclick = () => act(async () => {
    const text = at("note").value.trim();
    if (!text) return;
    await keep("text", "text/plain", utf8(text));
    at("note").value = "";
  });
  at("speak").onclick = () => act(speak);
  at("photo").onchange = () => act(async () => {
    const [photo] = at("photo").files;
    if (!photo) return;
    at("photo").value = "";
    if (!["image/jpeg", "image/png", "image/webp"].includes(photo.type)) throw new Problem("kind");
    await keep("photo", photo.type, await photo.arrayBuffer());
  });
  at("send").onclick = () => act(send);
  act(async () => {
    if (await known()) say(words.ready);
  });
}

start();
