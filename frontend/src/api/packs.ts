import { hold, holding } from "@/lib/held";
import { apiBase, type ApiResult, del, friendlyCaughtError, friendlyError, get, post, workspaceHeaders } from "./base";

const root = "/api/packs";
const installedPath = (id: string, what = "") => `${root}/installed/${encodeURIComponent(id)}${what}`;
const runPath = (id: string) => `${root}/runs/${encodeURIComponent(id)}`;

export type Text = { en: string; ko: string };
export type Schema = {
  type?: string | string[];
  description?: string;
  properties?: Record<string, Schema>;
  required?: string[];
  items?: Schema;
  enum?: unknown[];
  const?: unknown;
  default?: unknown;
  minimum?: number;
  maximum?: number;
  maxLength?: number;
  maxItems?: number;
  anyOf?: Schema[];
  oneOf?: Schema[];
};
export type InputSlot = { slot: string; media_types: string[]; required?: boolean; many?: boolean };
export type PackAction = { name: string; title: Text; description: Text; input: Schema; inputs?: InputSlot[]; effects?: string[] };
export type Capabilities = {
  graph?: boolean;
  documents?: string[];
  http?: { methods: string[]; hosts?: string[]; user_hosts?: boolean };
  store?: { max_mib: number; encrypted?: boolean };
  model?: boolean;
  native?: { devices?: string[]; apps?: string[]; loopback?: boolean; streams?: string[]; child_processes?: string[]; gpu?: boolean; inference?: string[] };
  nearby?: { page: string };
};
export type PackManifest = {
  id: string;
  version: string;
  kind: "wasm" | "native";
  name: Text;
  description: Text;
  license: string;
  labs?: boolean;
  capabilities: Capabilities;
  effects?: Array<{ kind: string; grade: string; title: Text }>;
  actions: PackAction[];
};
export type Pack = {
  manifest: PackManifest;
  publisher: string;
  installed: boolean;
  enabled: boolean;
  agreed: boolean;
  rights: string;
  hosts: string[];
  update: string | null;
  previous: boolean;
  ui: { url: string; gzip_bytes: number } | null;
  approvals: Record<string, string>;
  problem: string | null;
};
export type SignIn = { name: string; kind: "password" | "key"; user?: string; header?: string; addresses: string[] };
export type PackError = { code: string; message: string; field?: string };
export type PackFile = { name: string; media_type: string; size: number; sha256: string };
export type PackResult = { output: unknown; files: PackFile[]; proposals: unknown[]; effects: unknown[] };
export type PackRun = {
  id: string;
  pack: string;
  action: string;
  permille: number;
  message: string;
  status: "running" | "done" | "failed";
  result?: PackResult;
  error?: PackError;
};
export type PackQuestion = { id: string; run: string; kind: string; grade: string; summary: string; payload: unknown };
export type SentFile = { slot: string; file: string } | { slot: string; run: string; index: number };
export type PastRun = { id: string; pack: string; action: string; started_at_ms: number; running: boolean; files: PackFile[] };
export type RunOrder = {
  action: string;
  input: unknown;
  files: Array<SentFile>;
  locale: string;
  utc_offset_minutes: number;
};
export type NearbyPage = { pack: string; origin: string; numeric: string; seconds: number };
export type NearbyBox = { id: string; pack: string; label: string; items: Array<{ id: string; size: number }> };
export type NearbyLink = { box: string; fragment: string; label: string; share?: { run: string; index: number } };
export type Qr = { size: number; path: string } | null;
export type TrustedKey = { public_key: string; publisher: string };

const SLOW_MS = 120_000;

export const listPacks = () => get(root, { packs: [] as Pack[] });
export const installPack = (body: { pack: string } | { bundle: string; older?: boolean }) =>
  post(`${root}/install`, body, { pack: "", version: "" }, SLOW_MS);
export const enablePack = (id: string, rights: string) => post(installedPath(id, "/enable"), { rights }, {});
export const disablePack = (id: string) => post(installedPath(id, "/disable"), {}, {});
export const rollbackPack = (id: string) => post(installedPath(id, "/rollback"), {}, {}, SLOW_MS);
export const setPackHosts = (id: string, hosts: string[]) => post(installedPath(id, "/hosts"), { hosts }, {});
export const listSignIns = (id: string) => get(installedPath(id, "/sign-ins"), { sign_ins: [] as SignIn[], kept_in: "file" });
export const keepSignIn = (id: string, signIn: SignIn & { secret: string }) => post(installedPath(id, "/sign-ins"), signIn, {});
export const forgetSignIn = (id: string, name: string) => del(installedPath(id, `/sign-ins/${encodeURIComponent(name)}`), {});
export const removePack = (id: string, records: boolean) => del(installedPath(id, `?records=${records}`), {});
export const startPack = (id: string, order: RunOrder) => post(installedPath(id, "/runs"), order, { run: "" });
export const getPackRun = (id: string) => get(runPath(id), { run: {} as PackRun, questions: [] as PackQuestion[] });
export const listPackRuns = () => get(`${root}/runs`, { runs: [] as PastRun[] });
export const cancelPackRun = (id: string) => del(runPath(id), {});
export const answerPackQuestion = (id: string, approve: boolean) =>
  post(`${root}/questions/${encodeURIComponent(id)}`, { approve }, {});
export const listPackKeys = () => get(`${root}/keys`, { keys: [] as TrustedKey[] });
export const trustPackKey = (key: TrustedKey) => post(`${root}/keys`, key, {});
export const revokePackKey = (key: string) => del(`${root}/keys/${encodeURIComponent(key)}`, {});
export const seeNearby = () => get(`${root}/nearby`, { on: null as NearbyPage | null, boxes: [] as NearbyBox[] });
export const seeNearbyAuthority = () =>
  get(`${root}/nearby/authority`, { name: "", fingerprint: "", page: null as { url: string; qr: Qr } | null });
export const openNearby = (pack: string, minutes: number) => post(`${root}/nearby/on`, { pack, minutes }, { on: null as NearbyPage | null });
export const closeNearby = () => post(`${root}/nearby/off`, {}, {});
export const linkNearby = (link: NearbyLink) => post(`${root}/nearby/links`, link, { url: "", qr: null as Qr });
const boxPath = (box: string) => `${root}/nearby/boxes/${encodeURIComponent(box)}`;
export const removeNearbyBox = (box: string) => del(boxPath(box), {});
export const takeNearbyItem = (box: string, item: string) => post(`${boxPath(box)}/items/${encodeURIComponent(item)}`, {}, { file: "", size: 0 });
export const removeNearbyItem = (box: string, item: string) => del(`${boxPath(box)}/items/${encodeURIComponent(item)}`, {});

async function send<T>(path: string, file: File, shape: T): Promise<ApiResult<T>> {
  const letGo = hold();
  const query = new URLSearchParams({ name: file.name, media_type: file.type });
  try {
    const res = await fetch(`${await apiBase()}${root}/${path}?${query}`, {
      method: "POST",
      credentials: "include",
      headers: { ...workspaceHeaders(), "Content-Type": "application/octet-stream" },
      body: file,
    });
    const data = await res.json().catch(() => null);
    if (res.ok) return { ok: true, status: res.status, data: data as T, source: "live" };
    return { ok: false, status: res.status, data: shape, source: "unavailable", error: friendlyError(data, res.statusText) };
  } catch (error) {
    return { ok: false, status: 0, data: shape, source: "unavailable", error: friendlyCaughtError(error, "") };
  } finally {
    letGo();
  }
}

export const sendPackFile = (file: File) => send("files", file, { file: "", size: 0 });
export const previewBundle = (file: File) => send("bundles", file, { bundle: "", pack: null as Pack | null });

export const openPackFile = holding(async function openPackFile(run: string, index: number): Promise<{ url: string } | { error: string }> {
  try {
    const res = await fetch(`${await apiBase()}${runPath(run)}/files/${index}`, { credentials: "include", headers: workspaceHeaders() });
    if (!res.ok) return { error: friendlyError(await res.json().catch(() => null), res.statusText) };
    return { url: URL.createObjectURL(await res.blob()) };
  } catch (error) {
    return { error: friendlyCaughtError(error, "") };
  }
});

export const savePackFile = holding(async function savePackFile(run: string, index: number, name: string): Promise<{ ok: boolean; error?: string }> {
  const file = await openPackFile(run, index);
  if ("error" in file) return { ok: false, error: file.error };
  const anchor = document.createElement("a");
  anchor.href = file.url;
  anchor.download = name;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  URL.revokeObjectURL(file.url);
  return { ok: true };
});
