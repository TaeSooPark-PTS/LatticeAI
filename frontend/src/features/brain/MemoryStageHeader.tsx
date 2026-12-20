import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import { StudioObject } from "../spatial/StudioObject";
import { openSpatialGraph } from "../spatial/navigation";

export function MemoryStageHeader({ language }: { language: Language }) {
  return <header className="studio-card memory-stage">
    <StudioObject asset="source-capsule" label={t(language, "studio.memory")} />
    <div className="studio-row"><button onClick={() => openSpatialGraph(false)}>{t(language, "studio.graph")}</button></div>
  </header>;
}
