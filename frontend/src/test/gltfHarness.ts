import { readFileSync } from "node:fs";
import { vi } from "vitest";

export function serveSculptures() {
  const fetch = vi.fn(async (url: string) => {
    const name = url.split("/").at(-1)!;
    const bytes = readFileSync(`frontend/src/assets/spatial/${name}`);
    return { ok: true, arrayBuffer: async () => new Uint8Array(bytes).buffer };
  });
  vi.stubGlobal("fetch", fetch);
  return fetch;
}
