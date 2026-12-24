import type { ThemeToken, TokenMap } from "./themeBundle";

type Triplet = [number, number, number];

const clamp = (value: number) => Math.min(1, Math.max(0, value));

function hslOf(color: string): Triplet {
  return color.split(" ").map(Number.parseFloat) as Triplet;
}

export function toRgb(color: string): Triplet {
  const [hue, saturation, lightness] = hslOf(color);
  const light = lightness / 100;
  const chroma = (saturation / 100) * Math.min(light, 1 - light);
  const channel = (offset: number) => {
    const at = (offset + hue / 30) % 12;
    return light - chroma * Math.max(-1, Math.min(at - 3, 9 - at, 1));
  };
  return [channel(0), channel(8), channel(4)];
}

export function toHex(color: string): string {
  return `#${toRgb(color).map((value) => Math.round(clamp(value) * 255).toString(16).padStart(2, "0")).join("")}`;
}

export function fromHex(hex: string): string {
  const [red, green, blue] = [1, 3, 5].map((at) => Number.parseInt(hex.slice(at, at + 2), 16) / 255) as Triplet;
  const high = Math.max(red, green, blue);
  const low = Math.min(red, green, blue);
  const light = (high + low) / 2;
  const span = high - low;
  let hue = 0;
  if (span) {
    if (high === red) hue = ((green - blue) / span + 6) % 6;
    else if (high === green) hue = (blue - red) / span + 2;
    else hue = (red - green) / span + 4;
  }
  const saturation = span ? span / (1 - Math.abs(2 * light - 1)) : 0;
  const round = (value: number) => Math.round(value * 100) / 100;
  return `${round(hue * 60)} ${round(saturation * 100)}% ${round(light * 100)}%`;
}

export const linear = (value: number) => (value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4);

function luminance(color: string): number {
  const [red, green, blue] = toRgb(color).map(linear) as Triplet;
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

export function contrast(a: string, b: string): number {
  const [first, second] = [luminance(a), luminance(b)];
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
}

export const SURFACES = [
  "bg", "bg-elevated", "surface", "surface-overlay", "surface-raised", "stage-bg",
] as const satisfies readonly ThemeToken[];

export const INKS = [
  "fg", "fg-muted", "fg-faint", "primary", "trace-active", "trace-historical", "success", "warning", "danger",
  "memory", "knowledge", "connection", "act", "map", "library",
] as const satisfies readonly ThemeToken[];

export type ContrastIssue = { ink: ThemeToken; surface: ThemeToken; ratio: number };

export function contrastIssues(tokens: Required<TokenMap>, minimum: number): ContrastIssue[] {
  const pairs: Array<[ThemeToken, ThemeToken]> = [
    ...INKS.flatMap((ink) => SURFACES.map((surface): [ThemeToken, ThemeToken] => [ink, surface])),
    ["primary-foreground", "primary"],
    ["destructive-foreground", "danger"],
    ["fg", "stage-horizon"],
    ["fg-muted", "muted"],
  ];
  const worst = new Map<ThemeToken, ContrastIssue>();
  for (const [ink, surface] of pairs) {
    const ratio = contrast(tokens[ink], tokens[surface]);
    if (ratio < minimum && ratio < (worst.get(ink)?.ratio ?? minimum)) worst.set(ink, { ink, surface, ratio });
  }
  return [...worst.values()].sort((a, b) => a.ratio - b.ratio);
}
