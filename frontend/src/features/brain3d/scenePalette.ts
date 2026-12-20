import { Color, SRGBColorSpace } from "three";

export function scenePalette() {
  const styles = getComputedStyle(document.documentElement);
  function read(name: string) {
    const [h, s, l] = styles.getPropertyValue(name).trim().split(/\s+/).map(parseFloat);
    return new Color().setHSL(h! / 360, s! / 100, l! / 100, SRGBColorSpace);
  }
  return {
    stage: read("--stage-bg"),
    key: read("--brain-core"),
    rim: read("--brain-halo"),
    fill: read("--brain-sheen"),
    active: read("--trace-active"),
    history: read("--trace-historical"),
    dim: read("--border-strong"),
    duration: parseFloat(styles.getPropertyValue("--lt-camera-duration")),
  };
}

export type Palette = ReturnType<typeof scenePalette>;
