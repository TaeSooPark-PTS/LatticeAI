import { t } from "@/i18n";
import "@/i18n/signing";
import { useAppStore } from "@/store/appStore";
import type { components } from "./openapi";

type Question = components["schemas"]["VaultSigningOptions"];
type Unsigned = "unsupported" | "address" | "none" | "cancelled";

const HEADER = "x-lattice-signature";

export function fromBase64Url(text: string): Uint8Array<ArrayBuffer> {
  const plain = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(plain, (letter) => letter.charCodeAt(0));
}

export function toBase64Url(raw: BufferSource): string {
  const bytes = ArrayBuffer.isView(raw) ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength) : new Uint8Array(raw);
  let plain = "";
  for (const byte of bytes) plain += String.fromCharCode(byte);
  return btoa(plain).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function hasSecurityKeys(): boolean {
  return typeof window.PublicKeyCredential === "function" && window.isSecureContext && !window.__TAURI_INTERNALS__;
}

async function signature(question: Question): Promise<string> {
  const credential = (await navigator.credentials.get({
    publicKey: {
      challenge: fromBase64Url(question.challenge),
      rpId: question.rp_id,
      userVerification: "required",
      allowCredentials: question.keys.map((id) => ({ type: "public-key", id: fromBase64Url(id) })),
    },
  })) as PublicKeyCredential;
  const answer = credential.response as AuthenticatorAssertionResponse;
  const assertion = {
    id: credential.id,
    client_data: toBase64Url(answer.clientDataJSON),
    authenticator_data: toBase64Url(answer.authenticatorData),
    signature: toBase64Url(answer.signature),
  };
  return toBase64Url(new TextEncoder().encode(JSON.stringify(assertion)));
}

function unsigned(why: Unsigned): Response {
  const detail = t(useAppStore.getState().language, `signing.${why}`);
  return Response.json({ error: "signature_required", detail }, { status: 428 });
}

export async function sendSigned(request: Request): Promise<Response> {
  if (!hasSecurityKeys()) return unsigned("unsupported");
  const body = await request.arrayBuffer();
  const { origin, pathname } = new URL(request.url);
  const asked = await fetch(`${origin}/api/vault/signing/options`, {
    method: "POST",
    credentials: "include",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      method: request.method,
      path: pathname,
      body_sha256: toBase64Url(await crypto.subtle.digest("SHA-256", body)),
    }),
  });
  if (!asked.ok) return unsigned("address");
  const question = (await asked.json()) as Question;
  if (!question.keys.length) return unsigned("none");
  const headers = new Headers(request.headers);
  try {
    headers.set(HEADER, await signature(question));
  } catch {
    return unsigned("cancelled");
  }
  return fetch(request.url, {
    method: request.method,
    credentials: "include",
    headers,
    body: body.byteLength ? body : undefined,
  });
}
