import type { Theme } from "@/store/appStore";
import type { TokenMap } from "./themeBundle";

export const PALETTES = {
  "high-contrast": {
    dark: {
      bg: "0 0% 0%", "bg-elevated": "0 0% 4%", surface: "0 0% 5%", "surface-raised": "0 0% 8%",
      "surface-sunken": "0 0% 0%", "surface-overlay": "0 0% 6%", muted: "0 0% 13%", input: "0 0% 70%",
      fg: "0 0% 100%", "fg-muted": "0 0% 88%", "fg-faint": "0 0% 82%",
      primary: "187 100% 62%", "primary-foreground": "0 0% 0%", secondary: "0 0% 14%",
      border: "0 0% 64%", "border-subtle": "0 0% 45%", "border-strong": "0 0% 88%",
      "stage-bg": "0 0% 0%", "stage-horizon": "217 60% 14%",
      "trace-active": "182 100% 70%", "trace-historical": "221 20% 80%",
      memory: "165 90% 62%", knowledge: "205 100% 74%", connection: "285 100% 82%",
      map: "54 100% 62%", act: "28 100% 68%", library: "195 100% 86%",
      success: "150 90% 60%", warning: "48 100% 62%", danger: "6 100% 76%", "destructive-foreground": "0 0% 0%",
    },
    light: {
      bg: "0 0% 100%", "bg-elevated": "0 0% 100%", surface: "0 0% 100%", "surface-raised": "0 0% 100%",
      "surface-sunken": "0 0% 95%", "surface-overlay": "0 0% 100%", muted: "0 0% 92%", input: "0 0% 35%",
      fg: "0 0% 0%", "fg-muted": "0 0% 18%", "fg-faint": "0 0% 24%",
      primary: "224 100% 30%", "primary-foreground": "0 0% 100%", secondary: "0 0% 91%",
      border: "0 0% 38%", "border-subtle": "0 0% 55%", "border-strong": "0 0% 12%",
      "stage-bg": "0 0% 100%", "stage-horizon": "216 60% 93%",
      "trace-active": "230 100% 32%", "trace-historical": "220 20% 25%",
      memory: "176 100% 17%", knowledge: "217 100% 30%", connection: "285 100% 28%",
      map: "45 100% 17%", act: "20 100% 25%", library: "200 100% 21%",
      success: "150 100% 16%", warning: "36 100% 19%", danger: "0 100% 30%", "destructive-foreground": "0 0% 100%",
    },
  },
  "red-green": {
    dark: {
      success: "225 92% 68%", warning: "53 95% 51%", danger: "18 72% 88%",
      memory: "167 99% 35%", knowledge: "206 86% 90%", connection: "291 96% 61%",
      map: "56 95% 52%", act: "35 63% 48%", library: "194 58% 45%",
    },
    light: {
      success: "235 97% 51%", warning: "50 95% 26%", danger: "333 55% 25%",
      memory: "175 63% 29%", knowledge: "234 90% 28%", connection: "267 95% 51%",
      map: "54 99% 24%", act: "29 53% 20%", library: "201 88% 36%",
    },
  },
  "blue-yellow": {
    dark: {
      success: "150 99% 60%", warning: "22 77% 86%", danger: "332 95% 61%",
      memory: "167 97% 68%", knowledge: "225 83% 66%", connection: "293 99% 69%",
      map: "57 89% 31%", act: "23 91% 49%", library: "202 75% 91%",
    },
    light: {
      success: "151 100% 25%", warning: "23 61% 21%", danger: "0 94% 42%",
      memory: "169 95% 25%", knowledge: "230 91% 53%", connection: "313 86% 42%",
      map: "53 74% 27%", act: "16 85% 21%", library: "202 52% 21%",
    },
  },
} as const satisfies Record<string, Record<Theme, TokenMap>>;

export type PaletteId = keyof typeof PALETTES;
export const PALETTE_IDS = Object.keys(PALETTES) as PaletteId[];
