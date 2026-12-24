import { create } from "zustand";
import { useAppStore } from "@/store/appStore";
import {
  applyTokens,
  parseThemeBundle,
  serializeThemeBundle,
  type LayoutPreset,
  type ThemeBundle,
} from "./themeBundle";

const STORAGE_KEY = "lattice.themeBundle";

type AppearanceState = {
  bundle: ThemeBundle | null;
  saved: boolean;
  apply: (bundle: ThemeBundle | null) => void;
  setLayout: (layout: LayoutPreset) => void;
};

function readStored(): ThemeBundle | null {
  try {
    const text = localStorage.getItem(STORAGE_KEY);
    const result = text ? parseThemeBundle(text) : null;
    return result?.ok ? result.bundle : null;
  } catch {
    return null;
  }
}

function store(bundle: ThemeBundle | null): boolean {
  try {
    if (bundle) localStorage.setItem(STORAGE_KEY, serializeThemeBundle(bundle));
    else localStorage.removeItem(STORAGE_KEY);
    return true;
  } catch {
    return false;
  }
}

function paint(bundle: ThemeBundle | null) {
  const root = document.documentElement;
  applyTokens(root, bundle?.modes[useAppStore.getState().theme] ?? {});
  root.dataset.layout = bundle?.layout ?? "standard";
}

export const useAppearance = create<AppearanceState>((set, get) => ({
  bundle: null,
  saved: true,
  apply: (bundle) => {
    paint(bundle);
    set({ bundle, saved: store(bundle) });
    useAppStore.setState((state) => ({ paletteRevision: state.paletteRevision + 1 }));
  },
  setLayout: (layout) => {
    const current = get().bundle;
    const next: ThemeBundle = {
      ...(current ?? { schema: "lattice.theme.v1", name: "Lattice", modes: {} }),
      layout,
    };
    get().apply(layout === "standard" && !Object.keys(next.modes).length ? null : next);
  },
}));

export function startAppearance(): () => void {
  const bundle = readStored();
  useAppearance.setState({ bundle });
  paint(bundle);
  return useAppStore.subscribe((state, previous) => {
    if (state.theme !== previous.theme) paint(useAppearance.getState().bundle);
  });
}
