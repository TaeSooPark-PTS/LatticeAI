import "@/i18n/studio";
import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { t, type Language } from "@/i18n";
import { createSpatialBookmark, deleteSpatialBookmark, listSpatialBookmarks, updateSpatialBookmark, type Bookmark, type BookmarkInput } from "@/api/spatial";
import { useAppStore } from "@/store/appStore";
import { presets } from "./CameraPresetBar";

export function SpatialBookmarksBar({ language, capture, restore }: {
  language: Language; capture: () => Omit<BookmarkInput, "name">; restore: (item: BookmarkInput) => void;
}) {
  const [name, setName] = useState("");
  const workspace = useAppStore(state => state.workspaceId);
  const list = useQuery({ queryKey: ["spatialBookmarks", workspace], queryFn: listSpatialBookmarks });
  const change = useMutation({
    mutationFn: async (item: Bookmark | string) => {
      if (typeof item === "object") return updateSpatialBookmark(item.id, { ...capture(), name: name.trim() || item.name });
      return item ? deleteSpatialBookmark(item) : createSpatialBookmark({ ...capture(), name: name.trim() });
    },
    onSuccess: (result, item) => {
      if (result.ok) {
        if (!item) setName("");
        void list.refetch();
      }
    },
  });
  return <div className="studio-row bookmark-bank">
    <input value={name} maxLength={64} placeholder={t(language, "studio.name")} aria-label={t(language, "studio.name")}
      onChange={e => setName(e.target.value)} />
    <button disabled={!name.trim() || change.isPending} onClick={() => change.mutate("")}>{t(language, "studio.save")}</button>
    {list.data?.data.bookmarks?.map(item => <span key={item.id}>
      <button disabled={!presets.includes(item.camera.preset)} onClick={() => restore(item)}>{item.name}</button>
      <button disabled={change.isPending} aria-label={t(language, "studio.update", { name: item.name })}
        onClick={() => change.mutate(item)}>↻</button>
      <button disabled={change.isPending} aria-label={t(language, "studio.remove", { name: item.name })}
        onClick={() => change.mutate(item.id)}>×</button>
    </span>)}
    <span role="alert">{change.data?.error || list.data?.error}</span>
  </div>;
}
