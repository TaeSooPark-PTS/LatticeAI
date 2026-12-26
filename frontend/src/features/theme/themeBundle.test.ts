import { describe, expect, it, vi } from "vitest";
import {
  applyTokens, MAX_BUNDLE_BYTES, normalizeColor, parseThemeBundle, serializeThemeBundle, THEME_SCHEMA, THEME_TOKENS,
} from "./themeBundle";

const text = (fields: Record<string, unknown>) => JSON.stringify({ schema: THEME_SCHEMA, name: "Mine", ...fields });
const withColor = (value: unknown) => text({ modes: { dark: { fg: value } } });

describe("theme bundles", () => {
  it("round-trips a valid bundle", () => {
    const source = text({ modes: { dark: { fg: "210 40% 98.5%" }, light: {} }, layout: "focus" });
    const result = parseThemeBundle(source);
    expect(result).toEqual({ ok: true, bundle: JSON.parse(source) });
    if (result.ok) expect(parseThemeBundle(serializeThemeBundle(result.bundle))).toEqual(result);
  });

  it.each([
    "red;} body{background:url(https://evil.test)}",
    "210 40% 98%; background: url(javascript:alert(1))",
    "url(https://evil.test/x)",
    "var(--fg)",
    "expression(alert(1))",
    "</style><script>alert(1)</script>",
    "210 40% 98%\n",
    "210 40% 98%/**/",
    "361 40% 50%",
    "210 101% 50%",
    "210 40% 101%",
    "1e2 40% 50%",
    "#ffffff",
    210,
    null,
    ["210 40% 98%"],
    { toString: "210 40% 98%" },
  ])("refuses %j as a color", (value) => {
    expect(normalizeColor(value)).toBeNull();
    expect(parseThemeBundle(withColor(value))).toEqual({ ok: false, problem: "color", at: "fg" });
  });

  it.each([
    ["json", "{", ""],
    ["field", "[]", ""],
    ["field", "null", ""],
    ["schema", JSON.stringify({ schema: "other", name: "x" }), ""],
    ["name", text({ name: "" }), ""],
    ["name", text({ name: 4 }), ""],
    ["name", text({ name: "x".repeat(61) }), ""],
    ["name", text({ name: "a\u202eb" }), ""],
    ["field", text({ script: "alert(1)" }), "script"],
    ["field", text({ css: "body{}" }), "css"],
    ["field", text({ modes: [] }), "modes"],
    ["field", text({ modes: { sepia: {} } }), "sepia"],
    ["field", text({ modes: { dark: "x" } }), "dark"],
    ["token", text({ modes: { dark: { "grad-hero": "0 0% 0%" } } }), "grad-hero"],
    ["token", text({ modes: { dark: { constructor: "0 0% 0%" } } }), "constructor"],
    ["token", `{"schema":"${THEME_SCHEMA}","name":"x","modes":{"dark":{"__proto__":"0 0% 0%"}}}`, "__proto__"],
    ["field", `{"schema":"${THEME_SCHEMA}","name":"x","__proto__":{"modes":{}}}`, "__proto__"],
    ["layout", text({ layout: "floating" }), ""],
    ["empty", text({ modes: {} }), ""],
    ["size", text({ name: "가".repeat(MAX_BUNDLE_BYTES / 3) }), ""],
  ])("names the %s problem", (problem, source, at) => {
    expect(parseThemeBundle(source)).toEqual({ ok: false, problem, at });
  });

  it("does not hide an unexpected failure", () => {
    vi.spyOn(TextEncoder.prototype, "encode").mockImplementation(() => {
      throw new RangeError("memory");
    });
    expect(() => parseThemeBundle("{}")).toThrow(RangeError);
    vi.restoreAllMocks();
  });

  it("writes only allowed custom properties and removes the ones left out", () => {
    const root = document.createElement("div");
    applyTokens(root, { danger: "6 80% 67%", fg: "red;} x{" });
    expect(root.style.getPropertyValue("--destructive")).toBe("6 80% 67%");
    expect([...root.style].sort()).toEqual(["--danger", "--danger-ink", "--destructive"]);
    applyTokens(root, {});
    expect(root.style).toHaveLength(0);
    expect(THEME_TOKENS.every((token) => /^[a-z-]+$/.test(token))).toBe(true);
  });
});
