import { create } from "zustand";
import { getPackRun, startPack, type Pack } from "@/api/packs";
import { useAppStore } from "@/store/appStore";

const KEPT = "lattice.labs";
const known = ["ambient-proactive", "hand-gesture-cmd"] as const;
type Lab = (typeof known)[number];

const LOOK_MS = 100;
const LONGEST_MS = 10_000;

function kept(): Lab[] {
  try {
    const names = (localStorage.getItem(KEPT) ?? "").split(",");
    return known.filter((lab) => names.includes(lab));
  } catch {
    return [];
  }
}

export const useLabs = create<{ on: Lab[] }>(() => ({ on: kept() }));

export function noteLabs(packs: Pack[]) {
  const on = known.filter((lab) => packs.some((pack) => pack.manifest.id === lab && pack.installed && pack.enabled && pack.agreed && !pack.problem));
  if (on.join() === useLabs.getState().on.join()) return;
  useLabs.setState({ on });
  try {
    if (on.length) localStorage.setItem(KEPT, on.join());
    else localStorage.removeItem(KEPT);
  } catch {
    return;
  }
}

export async function askLab<T>(lab: Lab, action: string, input: Record<string, unknown>): Promise<T | null> {
  const started = await startPack(lab, {
    action, input, files: [], locale: useAppStore.getState().language, utc_offset_minutes: -new Date().getTimezoneOffset(),
  });
  if (!started.ok) return null;
  for (let waited = 0; waited < LONGEST_MS; waited += LOOK_MS) {
    const seen = await getPackRun(started.data.run);
    if (!seen.ok || seen.data.run.status === "failed") return null;
    if (seen.data.run.status === "done") return (seen.data.run.result?.output as T | undefined) ?? null;
    await new Promise((resolve) => window.setTimeout(resolve, LOOK_MS));
  }
  return null;
}
