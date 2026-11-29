import { randomBytes } from "node:crypto";

export function nonce(): string {
  return randomBytes(24).toString("base64");
}

export function escapeHtml(value: unknown): string {
  const escapes: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
  return String(value ?? "").replace(/[&<>"']/g, (character) => escapes[character]);
}
