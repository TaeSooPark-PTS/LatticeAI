export const PLUGIN_PROTOCOL_VERSION = 1;
export const PLUGIN_CONNECT = "lattice.plugin.connect";
export const PLUGIN_UI_MAX_GZIP_BYTES = 120 * 1024;
export const PLUGIN_MESSAGE_MAX_CHARS = 64 * 1024;
export const PLUGIN_MIN_HEIGHT = 120;
export const PLUGIN_MAX_HEIGHT = 1200;
export const PLUGIN_NOTICE_MAX_CHARS = 280;
export const PLUGIN_ORIGIN_PORTS = { first: 4845, last: 4854 } as const;

const PLUGIN_ID = /^[a-z0-9][a-z0-9_-]{1,63}$/;
const REQUEST_ID = /^[\w-]{1,64}$/;
const NOTICE_LEVELS = ["info", "warning", "error"] as const;

export type PluginUi = { url: string; gzip_bytes: number };
export type PluginScreen = {
  id: string;
  name: string;
  permissions: string[];
  actions: string[];
  ui: PluginUi;
};
export type PluginScreenProblem = "id" | "disabled" | "url" | "size";
export type PluginNotice = { level: (typeof NOTICE_LEVELS)[number]; message: string };
export type PluginContext = {
  version: number;
  pluginId: string;
  permissions: string[];
  language: string;
  theme: string;
};
export type PluginRequest = { id: string } & (
  | { method: "context.get" }
  | { method: "ui.resize"; height: number }
  | { method: "ui.notify"; notice: PluginNotice }
  | { method: "action.run"; action: string; input: Record<string, unknown> }
);
export type PluginErrorCode =
  | "invalid_message"
  | "unknown_method"
  | "invalid_params"
  | "action_not_declared"
  | "too_many_requests"
  | "action_failed";
export type PluginReply =
  | { id: string | null; ok: true; result: unknown }
  | { id: string | null; ok: false; error: PluginErrorCode };
export type PluginEvent = { event: "context"; data: PluginContext };
export type ParsedRequest =
  | { ok: true; request: PluginRequest }
  | { ok: false; id: string | null; error: PluginErrorCode };

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function strings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
}

export function plainMessage(data: unknown): Record<string, unknown> | null {
  try {
    const text = JSON.stringify(data);
    return text.length <= PLUGIN_MESSAGE_MAX_CHARS ? record(JSON.parse(text)) : null;
  } catch {
    return null;
  }
}

export function isPluginUrl(value: unknown, pluginId: string, hostOrigin: string): value is string {
  if (typeof value !== "string" || !URL.canParse(value)) return false;
  const url = new URL(value);
  const port = Number(url.port);
  return url.protocol === "http:"
    && url.hostname === "127.0.0.1"
    && port >= PLUGIN_ORIGIN_PORTS.first
    && port <= PLUGIN_ORIGIN_PORTS.last
    && url.origin !== hostOrigin
    && !url.username
    && !url.password
    && url.pathname.startsWith(`/plugins/${pluginId}/`);
}

export function readPluginScreen(
  value: unknown,
  hostOrigin: string,
): { ok: true; screen: PluginScreen } | { ok: false; name: string; problem: PluginScreenProblem } | null {
  const plugin = record(value);
  const ui = record(plugin?.ui);
  if (!plugin || !ui) return null;
  const id = typeof plugin.id === "string" ? plugin.id : "";
  const name = typeof plugin.name === "string" && plugin.name.trim() ? plugin.name.trim() : id;
  const refuse = (problem: PluginScreenProblem) => ({ ok: false as const, name, problem });
  if (!PLUGIN_ID.test(id)) return refuse("id");
  if (plugin.installed !== true || plugin.enabled !== true) return refuse("disabled");
  if (!isPluginUrl(ui.url, id, hostOrigin)) return refuse("url");
  const size = ui.gzip_bytes;
  if (typeof size !== "number" || !(size > 0 && size <= PLUGIN_UI_MAX_GZIP_BYTES)) return refuse("size");
  return {
    ok: true,
    screen: {
      id,
      name,
      permissions: strings(plugin.permissions),
      actions: strings(record(plugin.provides)?.actions),
      ui: { url: ui.url, gzip_bytes: size },
    },
  };
}

export function parsePluginRequest(data: unknown, actions: readonly string[]): ParsedRequest {
  const message = plainMessage(data);
  const id = typeof message?.id === "string" && REQUEST_ID.test(message.id) ? message.id : null;
  const refuse = (error: PluginErrorCode): ParsedRequest => ({ ok: false, id, error });
  if (!message || !id) return refuse("invalid_message");
  const params = message.params === undefined ? {} : record(message.params);
  if (!params) return refuse("invalid_params");
  switch (message.method) {
    case "context.get":
      return { ok: true, request: { id, method: "context.get" } };
    case "ui.resize": {
      const { height } = params;
      if (typeof height !== "number") return refuse("invalid_params");
      const clamped = Math.round(Math.max(PLUGIN_MIN_HEIGHT, Math.min(PLUGIN_MAX_HEIGHT, height)));
      return { ok: true, request: { id, method: "ui.resize", height: clamped } };
    }
    case "ui.notify": {
      const level = NOTICE_LEVELS.find((item) => item === params.level);
      const text = typeof params.message === "string" ? params.message.trim() : "";
      if (!level || !text || text.length > PLUGIN_NOTICE_MAX_CHARS) return refuse("invalid_params");
      return { ok: true, request: { id, method: "ui.notify", notice: { level, message: text } } };
    }
    case "action.run": {
      const input = params.input === undefined ? {} : record(params.input);
      if (typeof params.action !== "string" || !input) return refuse("invalid_params");
      if (!actions.includes(params.action)) return refuse("action_not_declared");
      return { ok: true, request: { id, method: "action.run", action: params.action, input } };
    }
    default:
      return refuse("unknown_method");
  }
}
