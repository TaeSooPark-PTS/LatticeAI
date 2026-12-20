import { createContext, useState, useEffect } from "react";

export const qualities = ["high", "balanced", "dense", "reduced"] as const;
export type Quality = typeof qualities[number];
export const SpatialQuality = createContext<Quality>("balanced");

function preference(key: string, value?: string) {
  try {
    if (value === undefined) return localStorage.getItem(key);
    localStorage.setItem(key, value);
    return value;
  } catch {
    return null;
  }
}

function qualityOf(value: string | null | undefined) {
  return qualities.find((tier) => tier === value) ?? "balanced";
}

export function cycleQuality() {
  const tier = qualityOf(preference("lattice.quality"));
  setQuality(qualities[(qualities.indexOf(tier) + 1) % qualities.length]!);
}

function setQuality(value: string) {
  const tier = qualityOf(value);
  preference("lattice.quality", tier);
  window.dispatchEvent(new CustomEvent("lattice:quality", { detail: tier }));
}

export function useSpatialLayout() {
  const [collapsed, setCollapsed] = useState(() => preference("lattice.rail") !== "expanded");
  const [quality, update] = useState(() => qualityOf(preference("lattice.quality")));
  useEffect(() => {
    const sync = (e: Event) => update((e as CustomEvent<Quality>).detail);
    window.addEventListener("lattice:quality", sync);
    return () => window.removeEventListener("lattice:quality", sync);
  }, []);
  return {
    collapsed,
    quality,
    toggleRail() {
      preference("lattice.rail", collapsed ? "expanded" : "collapsed");
      setCollapsed(!collapsed);
    },
    setQuality,
  };
}
