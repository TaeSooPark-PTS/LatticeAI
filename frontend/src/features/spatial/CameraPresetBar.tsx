import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import type { CameraPreset } from "../brain3d/SpatialCamera";

export const presets = ["overview", "community", "focus", "retrieval", "timeline", "topology"] as const;

export function CameraPresetBar({ language, preset, choose }: {
  language: Language; preset: CameraPreset; choose: (preset: CameraPreset) => void;
}) {
  return <div className="studio-row camera-bank">
    {presets.map(key => <button key={key} aria-pressed={preset === key} onClick={() => choose(key)}>
      {t(language, `studio.${key}`)}
    </button>)}
  </div>;
}
