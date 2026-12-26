import { apiBase, type ApiResult, emptyFor, friendlyCaughtError, friendlyError, signedFetch, workspaceHeaders } from "./base";
import type { components } from "./openapi";
import { t } from "@/i18n";
import "@/i18n/devices";
import { useAppStore } from "@/store/appStore";

type Schemas = components["schemas"];
export type DeviceOverview = Schemas["DeviceOverview"];
export type DeviceSettings = Schemas["DeviceSettings"];
export type DevicePairing = Schemas["DevicePairing"];
export type PairedDevice = Schemas["PairedDevice"];
export type DeviceShare = Schemas["DeviceShare"];
export type DevicePolicy = Schemas["DevicePolicy"];
export type DeviceConflict = Schemas["DeviceConflict"];
export type RelayRoom = { invite: string | null; config: Record<string, unknown> | null };
export type AbsentFile = { node: string; title: string | null };

const root = "/api/devices";
const SLOW_MS = 120_000;
const CODES = ["off", "denied", "invalid", "conflict", "used", "unreachable", "storage"];

const peer = (id: string, what = "") => `/peers/${encodeURIComponent(id)}${what}`;
const share = (id: string, what = "") => `/shares/${encodeURIComponent(id)}${what}`;

export function deviceProblem(code: unknown): string | null {
  return CODES.includes(String(code)) ? t(useAppStore.getState().language, `devices.error.${code}`) : null;
}

async function send(method: string, path: string, body?: unknown): Promise<Response> {
  const isFile = body instanceof Blob;
  return signedFetch(`${await apiBase()}${root}${path}`, {
    method,
    credentials: "include",
    headers: { ...workspaceHeaders(), "Content-Type": isFile ? "application/octet-stream" : "application/json" },
    body: isFile ? body : body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(SLOW_MS),
  });
}

async function refusal<T>(res: Response, shape: T): Promise<ApiResult<T>> {
  const data = await res.json().catch(() => null);
  const known = deviceProblem(data?.code) ?? (res.status === 403 ? t(useAppStore.getState().language, "devices.error.admin") : null);
  return { ok: false, status: res.status, data: emptyFor(shape), source: "unavailable", error: known ?? friendlyError(data, res.statusText) };
}

async function ask<T>(method: string, path: string, shape: T, body?: unknown): Promise<ApiResult<T>> {
  try {
    const res = await send(method, path, body);
    if (!res.ok) return await refusal(res, shape);
    return { ok: true, status: res.status, data: (await res.json()) as T, source: "live" };
  } catch (error) {
    return { ok: false, status: 0, data: emptyFor(shape), source: "unavailable", error: friendlyCaughtError(error, t(useAppStore.getState().language, "devices.error.storage")) };
  }
}

export const devicesApi = {
  overview: () => ask("GET", "", {} as DeviceOverview),
  settings: (change: Partial<DeviceSettings>) => ask("PUT", "/settings", {} as DeviceSettings, change),
  sync: () => ask("POST", "/sync", {}),
  showCode: () => ask("POST", "/pairing", {} as DevicePairing),
  endPairing: () => ask("DELETE", "/pairing", {}),
  enterCode: (code: string) => ask("POST", "/pairing/join", {} as DevicePairing, { code }),
  confirm: (digits: string) => ask("POST", "/pairing/confirm", {} as DevicePairing, { digits }),
  revoke: (id: string) => ask("DELETE", peer(id), {}),
  makeRelay: (id: string, url: string) => ask("PUT", peer(id, "/relay"), { invite: null, config: null } as RelayRoom, { url }),
  joinRelay: (id: string, invite: string) => ask("PUT", peer(id, "/relay"), { invite: null, config: null } as RelayRoom, { invite }),
  dropRelay: (id: string) => ask("DELETE", peer(id, "/relay"), {}),
  share: (device: string, name: string, policy: DevicePolicy) => ask("POST", "/shares", { id: "" }, { device, name, policy }),
  choose: (id: string, policy: DevicePolicy) => ask("PUT", share(id), {}, policy),
  leave: (id: string) => ask("DELETE", share(id), {}),
  accept: (id: string) => ask("POST", share(id, "/accept"), {}),
  decline: (id: string) => ask("POST", share(id, "/decline"), {}),
  conflicts: (id: string) => ask("GET", share(id, "/conflicts"), { conflicts: [] as DeviceConflict[] }),
  keep: (id: string, document: string, branch: string) => ask("POST", share(id, `/conflicts/${encodeURIComponent(document)}`), {}, { branch }),
  files: (id: string) => ask("GET", share(id, "/files"), { files: [] as AbsentFile[] }),
  fetchFile: (id: string, node: string) => ask("POST", share(id, "/files"), { size: 0 }, { node }),
  moveRun: (id: string, run: string, device: string) => ask("POST", share(id, "/runs"), {}, { run, device }),
  readPack: (file: File) => ask("POST", "/pack", { edits: 0, changed: 0 }, file),
};

export function saveBlob(blob: Blob, name: string) {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  URL.revokeObjectURL(url);
}

export async function writePack(id: string, name: string, everything: boolean): Promise<ApiResult<object>> {
  try {
    const res = await send("GET", share(id, `/pack?everything=${everything}`));
    if (!res.ok) return await refusal(res, {});
    saveBlob(await res.blob(), `${name}.latticepack`);
    return { ok: true, status: res.status, data: {}, source: "live" };
  } catch (error) {
    return { ok: false, status: 0, data: {}, source: "unavailable", error: friendlyCaughtError(error, "") };
  }
}
