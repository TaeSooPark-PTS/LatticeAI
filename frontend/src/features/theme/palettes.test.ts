import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { contrastIssues, fromHex, linear, toHex, toRgb } from "./color";
import { PALETTE_IDS, PALETTES, type PaletteId } from "./palettes";
import { normalizeColor, THEME_MODES, THEME_TOKENS, type TokenMap } from "./themeBundle";

type Vision = "typical" | "protan" | "deutan" | "tritan";
const VISION: Record<Vision, number[][]> = {
  typical: [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
  protan: [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
  deutan: [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.01182, 0.04294, 0.968881]],
  tritan: [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.3039]],
};
const XYZ = [[0.4339, 0.3762, 0.1899], [0.2127, 0.7152, 0.0722], [0.0178, 0.1095, 0.8728]];

const multiply = (matrix: number[][], vector: number[]) =>
  matrix.map((row) => row.reduce((sum, value, index) => sum + value * vector[index]!, 0));

function lab(color: string, vision: Vision) {
  const seen = multiply(VISION[vision], toRgb(color).map(linear)).map((value) => Math.min(1, Math.max(0, value)));
  const [x, y, z] = multiply(XYZ, seen).map((v) => (v > 0.008856 ? Math.cbrt(v) : 7.787 * v + 16 / 116));
  return [116 * y! - 16, 500 * (x! - y!), 200 * (y! - z!)];
}

function closest(tokens: TokenMap, names: Array<keyof TokenMap>, vision: Vision) {
  let least = Infinity;
  for (const [index, first] of names.entries()) {
    for (const second of names.slice(index + 1)) {
      const [a, b] = [lab(tokens[first]!, vision), lab(tokens[second]!, vision)];
      least = Math.min(least, Math.hypot(...a.map((value, at) => value - b[at]!)));
    }
  }
  return least;
}

const sheet = readFileSync("frontend/src/styles/tokens.css", "utf8");

function complete(mode: "dark" | "light", override: TokenMap): Required<TokenMap> {
  const style = document.createElement("style");
  style.textContent = sheet;
  document.head.appendChild(style);
  document.documentElement.dataset.theme = mode;
  const computed = getComputedStyle(document.documentElement);
  const tokens = Object.fromEntries(
    THEME_TOKENS.map((token) => [token, normalizeColor(computed.getPropertyValue(`--${token}`).trim())]),
  );
  style.remove();
  delete document.documentElement.dataset.theme;
  return { ...tokens, ...override } as Required<TokenMap>;
}

const cases = PALETTE_IDS.flatMap((id) => THEME_MODES.map((mode) => [id, mode] as const));

describe("built-in palettes", () => {
  it.each(cases)("%s %s keeps text readable", (id, mode) => {
    const tokens = complete(mode, PALETTES[id][mode]);
    expect(Object.values(tokens).every((color) => normalizeColor(color) === color)).toBe(true);
    expect(contrastIssues(tokens, id === "high-contrast" ? 7 : 4.5)).toEqual([]);
  });

  it.each(THEME_MODES)("the default %s palette has no contrast issue", (mode) => {
    expect(contrastIssues(complete(mode, {}), 4.5)).toEqual([]);
  });

  it.each([
    ["red-green", "protan"], ["red-green", "deutan"], ["blue-yellow", "tritan"],
    ["red-green", "typical"], ["blue-yellow", "typical"],
  ] as Array<[PaletteId, Vision]>)("%s colors stay apart in %s vision", (id, vision) => {
    for (const mode of THEME_MODES) {
      const tokens = PALETTES[id][mode];
      expect(closest(tokens, ["success", "warning", "danger"], vision)).toBeGreaterThan(45);
      expect(closest(tokens, ["memory", "knowledge", "connection", "map", "act", "library"], vision))
        .toBeGreaterThan(20);
    }
  });
});

describe("color conversion", () => {
  it.each(["#000000", "#ffffff", "#ff0000", "#00ff00", "#0000ff", "#ff00aa", "#3f7a1c", "#808080"])(
    "keeps %s through HSL", (hex) => {
      const color = fromHex(hex);
      expect(normalizeColor(color)).toBe(color);
      expect(toHex(color)).toBe(hex);
    },
  );

  it("reports the worst pair of each ink first", () => {
    const issues = contrastIssues({ ...complete("light", {}), fg: "0 0% 90%", success: "150 60% 60%" }, 4.5);
    expect(issues.map((issue) => issue.ink)).toEqual(["fg", "success"]);
    expect(issues[0]!.ratio).toBeLessThan(1.3);
  });
});
