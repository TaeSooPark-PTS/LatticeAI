import { readFileSync } from "node:fs";
import { expect, it } from "vitest";
import { Color, SRGBColorSpace } from "three";

const sheet = readFileSync("frontend/src/styles/tokens.css", "utf8");

it.each(["dark", "light"])("keeps spatial %s text above the AA contrast minimum", (theme) => {
  const style = document.createElement("style");
  style.textContent = sheet;
  document.head.appendChild(style);
  const root = document.documentElement;
  root.dataset.theme = theme;
  const tokens = getComputedStyle(root);
  function luminance(key: string) {
    const [h, s, l] = tokens.getPropertyValue(`--${key}`).trim().split(/\s+/).map(parseFloat);
    const { r, g, b } = new Color().setHSL(h! / 360, s! / 100, l! / 100, SRGBColorSpace);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  }
  function check(text: string, background: string) {
    const a = luminance(text);
    const b = luminance(background);
    const ratio = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
    expect(ratio, `${text} on ${background}`).toBeGreaterThanOrEqual(4.5);
  }
  try {
    for (const surface of ["bg", "bg-elevated", "surface", "surface-overlay", "surface-raised", "stage-bg"]) {
      for (const token of [
        "fg", "fg-muted", "fg-faint", "primary", "trace-active", "trace-historical",
        "success", "warning", "danger", "memory", "knowledge", "connection", "act", "map", "library",
      ]) check(token, surface);
    }
    check("primary-foreground", "primary");
    check("destructive-foreground", "destructive");
    check("fg", "stage-horizon");
    check("muted-foreground", "muted");
  } finally {
    style.remove();
    delete root.dataset.theme;
  }
});
