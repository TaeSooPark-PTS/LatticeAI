import createClient from "openapi-fetch";
import type { paths } from "./openapi";
import {
  extractActionableError,
  localizeActionableBody,
  type ActionableError,
} from "./actionable";
import { t, type Language } from "@/i18n";
import { holding } from "@/lib/held";
import { useAppStore } from "@/store/appStore";

export type ApiResult<T = unknown> = {
  ok: boolean;
  status: number;
  data: T;
  source: "live" | "unavailable";
  error?: string;
  code?: string;
  actionable?: ActionableError;
};

type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
export type Query = Record<string, string | number | boolean | null | undefined>;
export type OpenApiClient = ReturnType<typeof createClient<paths>>;

const TIMEOUT_MS = 10_000;
const clients = new Map<string, OpenApiClient>();
let desktopBase: Promise<string | null> | null = null;

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
    __TAURI__?: {
      core?: {
        invoke?: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
      };
    };
    latticeDesktop?: {
      selectFolder?: () => Promise<string | null>;
    };
  }
}

function sameOriginBase() {
  return "";
}

function hasTauriBridge() {
  return Boolean(window.__TAURI_INTERNALS__ || window.__TAURI__?.core?.invoke);
}

async function tauriBackendOrigin(): Promise<string | null> {
  if (!hasTauriBridge()) return null;
  if (!desktopBase) {
    desktopBase = import("@tauri-apps/api/core")
      .then(({ invoke }) => invoke<string>("backend_origin"))
      .then((origin) => {
        if (!origin) {
          desktopBase = null;
          return null;
        }
        return origin;
      })
      .catch((err) => {
        console.warn("backend_origin IPC failed; clearing cache for retry", err);
        desktopBase = null;
        return null;
      });
  }
  return desktopBase;
}

export async function tauriInvoke<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T | null> {
  const globalInvoke = window.__TAURI__?.core?.invoke;
  if (globalInvoke) {
    try {
      return await globalInvoke<T>(command, args);
    } catch (err) {
      console.warn(`Tauri global invoke(${command}) failed`, err);
      return null;
    }
  }
  if (!window.__TAURI_INTERNALS__) return null;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<T>(command, args);
  } catch (err) {
    console.warn(`Tauri invoke(${command}) failed`, err);
    return null;
  }
}

export async function selectFolder(): Promise<string | null> {
  const tauriPath = await tauriInvoke<string | null>("select_folder");
  if (tauriPath) return tauriPath;
  try {
    const electronPath = await window.latticeDesktop?.selectFolder?.();
    return electronPath || null;
  } catch {
    return null;
  }
}

export async function apiBase() {
  const stateBase = useAppStore.getState().apiBase;
  if (stateBase) return stateBase;
  const desktop = await tauriBackendOrigin();
  if (desktop) {
    useAppStore.getState().setApiBase(desktop);
    return desktop;
  }
  return sameOriginBase();
}

async function held(request: Request): Promise<() => Request> {
  const body = await request.arrayBuffer();
  return () => new Request(request, body.byteLength ? { body } : undefined);
}

async function sendOrSign(input: Request | string, init?: RequestInit): Promise<Response> {
  const copy = input instanceof Request ? await held(input) : null;
  const response = await fetch(copy ? copy() : input, init);
  if (response.status !== 428) return response;
  const { sendSigned } = await import("./signing");
  return sendSigned(copy ? copy() : new Request(new URL(String(input), window.location.href), { ...init, signal: null }));
}

const heldFetch = holding(sendOrSign);

export function signedFetch(input: Request | string, init?: RequestInit): Promise<Response> {
  const method = init?.method ?? (input instanceof Request ? input.method : "GET");
  return (method === "GET" ? sendOrSign : heldFetch)(input, init);
}

function clientFor(baseUrl: string) {
  if (!clients.has(baseUrl)) {
    clients.set(baseUrl, createClient<paths>({ baseUrl, credentials: "include", fetch: signedFetch }));
  }
  return clients.get(baseUrl)!;
}

export function emptyFor<T>(shape: T): T {
  if (Array.isArray(shape)) return [] as T;
  if (shape && typeof shape === "object") {
    return { ...(shape as Record<string, unknown>) } as T;
  }
  return shape;
}

export function workspaceHeaders(): Record<string, string> {
  const workspaceId = useAppStore.getState().workspaceId;
  return {
    "X-Lattice-Client": "web",
    "X-Lattice-Language": uiLanguage(),
    ...(workspaceId ? { "X-Workspace-Id": workspaceId } : {}),
  };
}

export function uiLanguage(): Language {
  try {
    return useAppStore.getState().language;
  } catch {
    return "ko";
  }
}

function unreachableMessage() {
  return t(uiLanguage(), "api.error.unreachable");
}

function requestFailedMessage(status: number) {
  return t(uiLanguage(), "api.error.request", { status });
}

export function friendlyError(error: unknown, fallback: string) {
  if (!error) return fallback;
  const actionable = extractActionableError(error);
  if (actionable) return localizeActionableBody(actionable, uiLanguage());
  const record =
    typeof error === "object" && error !== null
      ? error as Record<string, unknown>
      : null;
  const detail = record?.detail;
  if (typeof detail === "string") return detail;
  const detailRecord =
    typeof detail === "object" && detail !== null
      ? detail as Record<string, unknown>
      : null;
  if (detailRecord) {
    const message =
      detailRecord.user_message ||
      detailRecord.reason ||
      detailRecord.action ||
      detailRecord.status;
    if (message) return String(message);
  }
  const message = record?.message || record?.error;
  if (message) return String(message);
  return fallback;
}

export function friendlyCaughtError(error: unknown, fallback: string) {
  const message = error instanceof Error ? error.message : String(error);
  if (/not valid JSON|Unexpected token|JSON/i.test(message)) return fallback;
  if (/aborted|abort|timed?\s?out/i.test(message)) {
    return t(uiLanguage(), "api.error.timeout");
  }
  if (/failed to fetch|load failed|networkerror|network request failed/i.test(message)) {
    return t(uiLanguage(), "api.error.unreachable");
  }
  return message || fallback;
}

export async function apiJson<T>(
  method: HttpMethod,
  path: string,
  opts: {
    body?: unknown;
    query?: Query;
    headers?: Record<string, string>;
    shape: T;
    timeoutMs?: number;
    signal?: AbortSignal;
  },
): Promise<ApiResult<T>> {
  const headers = { ...workspaceHeaders(), ...(opts.headers || {}) };
  const base = await apiBase();
  const client = clientFor(base);
  const ctrl = new AbortController();
  const timer = window.setTimeout(() => ctrl.abort(), opts.timeoutMs ?? TIMEOUT_MS);
  const signal = opts.signal ? AbortSignal.any([ctrl.signal, opts.signal]) : ctrl.signal;
  try {
    const request = {
      body: opts.body,
      params: { query: opts.query || {} },
      headers,
      signal,
    } as never;
    const call =
      method === "GET" ? client.GET :
      method === "POST" ? client.POST :
      method === "PUT" ? client.PUT :
      method === "PATCH" ? client.PATCH :
      client.DELETE;
    const result = await (
      call as unknown as (
        p: never,
        r: never,
      ) => Promise<{ data?: unknown; error?: unknown; response: Response }>
    )(path as never, request);
    const { data, error, response } = result;
    if (response.status === 204 && method === "DELETE") {
      return { ok: true, status: response.status, data: opts.shape, source: "live" };
    }
    if (response.ok && data !== undefined) {
      return { ok: true, status: response.status, data: data as T, source: "live" };
    }
    const actionable = extractActionableError(error);
    const code = (error as { code?: unknown } | undefined)?.code;
    return {
      ok: false,
      status: response.status,
      data: emptyFor(opts.shape),
      source: "unavailable",
      ...(typeof code === "string" ? { code } : {}),
      error: actionable
        ? localizeActionableBody(actionable, uiLanguage())
        : friendlyError(error, requestFailedMessage(response.status)),
      ...(actionable ? { actionable } : {}),
    };
  } catch (err) {
    return {
      ok: false,
      status: 0,
      data: emptyFor(opts.shape),
      source: "unavailable",
      error: friendlyCaughtError(err, unreachableMessage()),
    };
  } finally {
    window.clearTimeout(timer);
  }
}

export async function openApiJson<T>(
  shape: T,
  execute: (
    client: OpenApiClient,
    signal: AbortSignal,
  ) => Promise<{ data?: T; error?: unknown; response: Response }>,
): Promise<ApiResult<T>> {
  const base = await apiBase();
  const client = clientFor(base);
  const ctrl = new AbortController();
  const timer = window.setTimeout(() => ctrl.abort(), TIMEOUT_MS);
  try {
    const { data, error, response } = await execute(client, ctrl.signal);
    if (response.ok && data !== undefined) {
      return { ok: true, status: response.status, data, source: "live" };
    }
    const actionable = extractActionableError(error);
    return {
      ok: false,
      status: response.status,
      data: emptyFor(shape),
      source: "unavailable",
      error: actionable
        ? localizeActionableBody(actionable, uiLanguage())
        : friendlyError(error, requestFailedMessage(response.status)),
      ...(actionable ? { actionable } : {}),
    };
  } catch (err) {
    return {
      ok: false,
      status: 0,
      data: emptyFor(shape),
      source: "unavailable",
      error: friendlyCaughtError(err, unreachableMessage()),
    };
  } finally {
    window.clearTimeout(timer);
  }
}

export function get<T>(path: string, shape: T, query?: Query, signal?: AbortSignal) {
  return apiJson<T>("GET", path, { query, shape, signal });
}

export function post<T>(path: string, body: unknown, shape: T, timeoutMs?: number) {
  return apiJson<T>("POST", path, { body, shape, timeoutMs });
}

export function put<T>(path: string, body: unknown, shape: T, timeoutMs?: number) {
  return apiJson<T>("PUT", path, { body, shape, timeoutMs });
}

export function patch<T>(path: string, body: unknown, shape: T) {
  return apiJson<T>("PATCH", path, { body, shape });
}

export function del<T>(path: string, shape: T) {
  return apiJson<T>("DELETE", path, { shape });
}
