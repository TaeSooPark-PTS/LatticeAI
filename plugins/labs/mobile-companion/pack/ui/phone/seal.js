"use strict";

const MARK = "LPM1";
const HELLO = "lattice phone hello";
const MEMO = "lattice phone memo";
const BATCH = "lattice phone batch";

const utf8 = (text) => new TextEncoder().encode(text);

function joined(...parts) {
  const all = new Uint8Array(parts.reduce((sum, part) => sum + part.byteLength, 0));
  let at = 0;
  for (const part of parts) {
    all.set(new Uint8Array(part.buffer ?? part, part.byteOffset ?? 0, part.byteLength), at);
    at += part.byteLength;
  }
  return all;
}

function base64(bytes) {
  let text = "";
  for (const byte of new Uint8Array(bytes)) text += String.fromCharCode(byte);
  return btoa(text);
}

const plain = (text) => Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

function number(value, size) {
  const bytes = new Uint8Array(size);
  for (let at = size - 1, rest = value; at >= 0; at -= 1, rest = Math.floor(rest / 256)) bytes[at] = rest % 256;
  return bytes;
}

const hash = async (bytes) => new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));

const framed = (head, ...rest) => {
  const text = utf8(JSON.stringify(head));
  return joined(number(text.length, 4), text, ...rest);
};

async function seal(computer, text, purpose, device) {
  const curve = { name: "ECDH", namedCurve: "P-256" };
  const other = await crypto.subtle.importKey("raw", computer, curve, false, []);
  const own = await crypto.subtle.generateKey(curve, false, ["deriveBits"]);
  const salt = new Uint8Array(await crypto.subtle.exportKey("raw", own.publicKey));
  const shared = await crypto.subtle.deriveBits({ name: "ECDH", public: other }, own.privateKey, 256);
  const start = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const way = { name: "HKDF", hash: "SHA-256", salt, info: utf8(purpose) };
  const key = await crypto.subtle.deriveKey(way, start, { name: "AES-GCM", length: 256 }, false, ["encrypt"]);
  const how = { name: "AES-GCM", iv: new Uint8Array(12), additionalData: utf8(device) };
  return joined(utf8(MARK), salt, await crypto.subtle.encrypt(how, key, text));
}

async function challengeOf(device, count, memos) {
  const hashes = await Promise.all(memos.map(hash));
  return hash(joined(utf8(BATCH), utf8(device), number(count, 8), ...hashes));
}
