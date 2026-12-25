"use strict";

const utf8 = (text) => new TextEncoder().encode(text);
const plain = (text) => Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (c) => c.charCodeAt(0));

async function keyFor(secret, purpose) {
  const start = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  const way = { name: "HKDF", hash: "SHA-256", salt: new Uint8Array(32), info: utf8(purpose) };
  const key = await crypto.subtle.deriveKey(way, start, { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
  const how = (iv) => ({ name: "AES-GCM", iv, additionalData: utf8(purpose) });
  return {
    async close(value) {
      const iv = crypto.getRandomValues(new Uint8Array(12));
      const closed = new Uint8Array(await crypto.subtle.encrypt(how(iv), key, utf8(JSON.stringify(value))));
      const all = new Uint8Array(12 + closed.length);
      all.set(iv);
      all.set(closed, 12);
      return all;
    },
    async open(sealed) {
      const text = await crypto.subtle.decrypt(how(sealed.slice(0, 12)), key, sealed.slice(12));
      return JSON.parse(new TextDecoder().decode(text));
    },
  };
}
