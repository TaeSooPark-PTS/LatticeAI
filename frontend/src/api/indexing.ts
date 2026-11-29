import { get, post } from "./base";

export type IndexingSource = {
  id: string;
  watch_enabled: boolean;
  watch_active: boolean;
};

export const indexingApi = {
  sources: () => get("/workspace/indexing", { sources: [] as IndexingSource[] }),
  setWatching: (sourceId: string, enabled: boolean) =>
    post(`/workspace/indexing/${encodeURIComponent(sourceId)}/${enabled ? "resume" : "pause"}`, {}, {}),
};
