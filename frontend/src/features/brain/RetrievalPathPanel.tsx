import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { openSpatialGraph } from "../spatial/navigation";

export function RetrievalPathPanel({ language }: { language: Language }) {
  const trace = useAppStore(state => state.activeFiringTrace);
  return trace && <div className="studio-row retrieval-path">
    <span>{t(language, "studio.trace", { count: trace.edges.length })}</span>
    <button onClick={() => openSpatialGraph(false)}>{t(language, "studio.graph")}</button>
  </div>;
}
