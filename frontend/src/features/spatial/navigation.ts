import { useAppStore } from "@/store/appStore";
import { navigateHash } from "../brain/navigation";

export function openSpatialGraph(studio: boolean) {
  const store = useAppStore.getState();
  store.setGraphViewMode("3d");
  store.setExportOpen(studio);
  navigateHash("/knowledge-graph");
}
