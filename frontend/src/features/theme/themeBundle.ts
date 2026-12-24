import type { Theme } from "@/store/appStore";

export const THEME_SCHEMA = "lattice.theme.v1";
export const MAX_BUNDLE_BYTES = 16_384;
export const MAX_NAME_LENGTH = 60;

const TOKEN_ALIASES = {
  bg: ["background"],
  "bg-elevated": [],
  surface: ["card"],
  "surface-raised": [],
  "surface-sunken": [],
  "surface-overlay": [],
  muted: [],
  input: [],
  fg: ["foreground", "card-foreground", "secondary-foreground"],
  "fg-muted": ["muted-foreground"],
  "fg-faint": ["faint"],
  primary: ["accent", "ring"],
  "primary-foreground": [],
  secondary: [],
  border: [],
  "border-subtle": [],
  "border-strong": [],
  "stage-bg": [],
  "stage-horizon": [],
  "trace-active": [],
  "trace-historical": [],
  "brain-core": [],
  "brain-halo": [],
  "brain-shade": [],
  "brain-sheen": [],
  memory: [],
  knowledge: ["ask"],
  connection: [],
  map: [],
  act: [],
  library: [],
  success: [],
  warning: ["warning-ink"],
  danger: ["destructive", "danger-ink"],
  "destructive-foreground": [],
} as const;

export type ThemeToken = keyof typeof TOKEN_ALIASES;
export type TokenMap = Partial<Record<ThemeToken, string>>;

export const THEME_TOKENS = Object.keys(TOKEN_ALIASES) as ThemeToken[];
export const THEME_MODES = ["dark", "light"] as const satisfies readonly Theme[];
export const LAYOUT_PRESETS = ["standard", "focus", "inspect", "mirrored"] as const;
export type LayoutPreset = (typeof LAYOUT_PRESETS)[number];

export type ThemeBundle = {
  schema: typeof THEME_SCHEMA;
  name: string;
  modes: Partial<Record<Theme, TokenMap>>;
  layout?: LayoutPreset;
};

export type BundleProblem = "size" | "json" | "schema" | "name" | "field" | "token" | "color" | "layout" | "empty";
export type BundleResult =
  | { ok: true; bundle: ThemeBundle }
  | { ok: false; problem: BundleProblem; at: string };

class BundleError extends Error {
  constructor(readonly problem: BundleProblem, readonly at = "") {
    super(problem);
  }
}

const COLOR = /^(\d{1,3}(?:\.\d{1,2})?) (\d{1,3}(?:\.\d{1,2})?)% (\d{1,3}(?:\.\d{1,2})?)%$/;

export function normalizeColor(value: unknown): string | null {
  const parts = typeof value === "string" ? COLOR.exec(value) : null;
  if (!parts) return null;
  const [hue, saturation, lightness] = parts.slice(1).map(Number) as [number, number, number];
  if (hue > 360 || saturation > 100 || lightness > 100) return null;
  return `${hue} ${saturation}% ${lightness}%`;
}

function entries(value: unknown, at: string): Array<[string, unknown]> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new BundleError("field", at);
  return Object.entries(value);
}

function readTokens(value: unknown, mode: string): TokenMap {
  const tokens: TokenMap = {};
  for (const [key, raw] of entries(value, mode)) {
    const token = THEME_TOKENS.find((name) => name === key);
    if (!token) throw new BundleError("token", key);
    const color = normalizeColor(raw);
    if (!color) throw new BundleError("color", key);
    tokens[token] = color;
  }
  return tokens;
}

function readName(value: unknown): string {
  const name = typeof value === "string" ? value.trim() : "";
  if (!name || name.length > MAX_NAME_LENGTH || /\p{C}/u.test(name)) throw new BundleError("name");
  return name;
}

function read(text: string): ThemeBundle {
  if (new TextEncoder().encode(text).length > MAX_BUNDLE_BYTES) throw new BundleError("size");
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new BundleError("json");
  }
  const fields = new Map(entries(parsed, ""));
  if (fields.get("schema") !== THEME_SCHEMA) throw new BundleError("schema");
  const bundle: ThemeBundle = { schema: THEME_SCHEMA, name: readName(fields.get("name")), modes: {} };
  for (const [key, value] of fields) {
    if (key === "schema" || key === "name") continue;
    if (key === "layout") {
      bundle.layout = LAYOUT_PRESETS.find((preset) => preset === value);
      if (!bundle.layout) throw new BundleError("layout");
    } else if (key === "modes") {
      for (const [name, tokens] of entries(value, key)) {
        const mode = THEME_MODES.find((item) => item === name);
        if (!mode) throw new BundleError("field", name);
        bundle.modes[mode] = readTokens(tokens, name);
      }
    } else {
      throw new BundleError("field", key);
    }
  }
  if (!Object.keys(bundle.modes).length && !bundle.layout) throw new BundleError("empty");
  return bundle;
}

export function parseThemeBundle(text: string): BundleResult {
  try {
    return { ok: true, bundle: read(text) };
  } catch (error) {
    if (!(error instanceof BundleError)) throw error;
    return { ok: false, problem: error.problem, at: error.at.slice(0, MAX_NAME_LENGTH) };
  }
}

export function serializeThemeBundle(bundle: ThemeBundle): string {
  return `${JSON.stringify(bundle, null, 2)}\n`;
}

export function applyTokens(root: HTMLElement, tokens: TokenMap): void {
  for (const token of THEME_TOKENS) {
    const color = normalizeColor(tokens[token]);
    for (const name of [token, ...TOKEN_ALIASES[token]]) {
      if (color) root.style.setProperty(`--${name}`, color);
      else root.style.removeProperty(`--${name}`);
    }
  }
}
