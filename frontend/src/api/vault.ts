import { apiBase, del, get, post, put, type ApiResult } from "./base";
import type { components } from "./openapi";
import { fromBase64Url, hasSecurityKeys, toBase64Url } from "./signing";

type Schemas = components["schemas"];
export type VaultOverview = Schemas["VaultOverview"];
export type VaultWithCode = Schemas["VaultWithCode"];
export type VaultPasskeys = Schemas["VaultPasskeys"];
export type VaultBackups = Schemas["VaultBackups"];
export type VaultBackup = Schemas["VaultBackup"];
export type VaultErasures = Schemas["VaultErasures"];
type KeyOptions = Schemas["VaultNewPasskeyOptions"];
type NewKey = Schemas["VaultNewPasskey"];

const root = "/api/vault";
const SLOW_MS = 180_000;
const overview = {} as VaultOverview;
const withCode = {} as VaultWithCode;
const keys: VaultPasskeys = { passkeys: [], signs_risky: false };
const backups = {} as VaultBackups;
const id = encodeURIComponent;

export const vaultApi = {
  overview: () => get(root, overview),
  protect: () => post(`${root}/protect`, {}, withCode, SLOW_MS),
  newCode: () => post(`${root}/recovery-code`, {}, withCode, SLOW_MS),
  changeKey: () => post(`${root}/change-key`, {}, overview, SLOW_MS),
  remove: () => post(`${root}/remove`, {}, overview, SLOW_MS),
  keys: () => get(`${root}/passkeys`, keys),
  keyOptions: () => post(`${root}/passkeys/options`, {}, {} as KeyOptions),
  addKey: (made: NewKey) => post(`${root}/passkeys`, made, keys, SLOW_MS),
  removeKey: (key: string) => del(`${root}/passkeys/${id(key)}`, keys),
  signing: (signs_risky: boolean, recovery_code?: string) => put(`${root}/signing`, { signs_risky, recovery_code }, keys, SLOW_MS),
  backups: () => get(`${root}/backups`, backups),
  setBackups: (wanted: Schemas["VaultBackupSettings"]) => put(`${root}/backups`, wanted, backups, SLOW_MS),
  takeBackup: (note: string) => post(`${root}/backups`, { note }, backups),
  checkBackups: () => post(`${root}/backups/check`, {}, backups),
  lookInto: (folder: string, code: string) => post(`${root}/backups/open`, { folder, code }, { snapshots: [] as VaultBackup[] }, SLOW_MS),
  deleteBackup: (backup: string) => del(`${root}/backups/${id(backup)}`, backups),
  restore: (wanted: Schemas["VaultRestore"]) => post(`${root}/restore`, wanted, backups, SLOW_MS),
  callOffRestore: () => del(`${root}/restore`, backups),
  erasures: () => get(`${root}/erase`, { available: false, workspaces: [], erasures: [] } as VaultErasures),
  erase: (wanted: Schemas["VaultErase"]) => post(`${root}/erase`, wanted, {} as Schemas["VaultErased"], SLOW_MS),
};

export async function keyPlace(): Promise<"here" | "unsupported" | { link: string }> {
  const base = new URL((await apiBase()) || window.location.origin);
  const numeric = /^[\d.]+$|^\[/.test(base.hostname);
  if (hasSecurityKeys() && !numeric) return "here";
  if (base.hostname !== "127.0.0.1" && base.hostname !== "[::1]" && !window.__TAURI_INTERNALS__) return "unsupported";
  return { link: `${base.protocol}//localhost${base.port ? `:${base.port}` : ""}/app` };
}

async function secretOf(made: PublicKeyCredential, asked: KeyOptions): Promise<string | undefined> {
  const told = made.getClientExtensionResults().prf;
  if (told?.results) return toBase64Url(told.results.first);
  if (!told?.enabled) return undefined;
  const used = (await navigator.credentials.get({
    publicKey: {
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      rpId: asked.rp_id,
      userVerification: "required",
      allowCredentials: [{ type: "public-key", id: made.rawId }],
      extensions: { prf: { eval: { first: fromBase64Url(asked.salt) } } },
    },
  })) as PublicKeyCredential;
  const found = used.getClientExtensionResults().prf?.results?.first;
  return found && toBase64Url(found);
}

export async function registerKey(label: string): Promise<ApiResult<VaultPasskeys> | null> {
  const asked = await vaultApi.keyOptions();
  if (!asked.ok) return { ...asked, data: keys };
  const question = asked.data;
  let made: NewKey;
  try {
    const credential = (await navigator.credentials.create({
      publicKey: {
        challenge: fromBase64Url(question.challenge),
        rp: { id: question.rp_id, name: "Lattice AI" },
        user: { id: fromBase64Url(question.user_id), name: question.user_name, displayName: question.user_name },
        pubKeyCredParams: question.algorithms.map((alg) => ({ type: "public-key", alg })),
        excludeCredentials: question.known.map((known) => ({ type: "public-key", id: fromBase64Url(known) })),
        authenticatorSelection: { userVerification: "required", residentKey: "preferred" },
        extensions: { prf: { eval: { first: fromBase64Url(question.salt) } } },
      },
    })) as PublicKeyCredential;
    const answer = credential.response as AuthenticatorAttestationResponse;
    made = {
      label,
      client_data: toBase64Url(answer.clientDataJSON),
      attestation: toBase64Url(answer.attestationObject),
      secret: await secretOf(credential, question).catch(() => undefined),
    };
  } catch {
    return null;
  }
  return vaultApi.addKey(made);
}
