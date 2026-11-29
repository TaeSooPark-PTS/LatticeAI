import { del, get, patch, post } from "./base";

import type { components } from "./openapi";

export type CollectionFilters = components["schemas"]["CollectionFilters"];
export type CollectionInput = components["schemas"]["CollectionCreate"];
export type SavedCollection = components["schemas"]["SavedCollection"];
export type CollectionRun = components["schemas"]["CollectionRun"];
type CollectionUpdate = components["schemas"]["CollectionUpdate"];

export function collectionHref(id: string) {
  return `/hybrid-search?collection=${encodeURIComponent(id)}`;
}

export const collectionsApi = {
  list: () => get<{ collections: SavedCollection[] }>("/api/collections", { collections: [] }),
  create: (input: CollectionInput) => post<SavedCollection | null>("/api/collections", input, null),
  update: (id: string, input: CollectionUpdate) => patch<SavedCollection | null>(`/api/collections/${encodeURIComponent(id)}`, input, null),
  remove: (id: string) => del(`/api/collections/${encodeURIComponent(id)}`, { deleted: false }),
  run: (id: string) => post<CollectionRun | null>(`/api/collections/${encodeURIComponent(id)}/run`, {}, null),
  seen: (id: string, ack: Pick<CollectionRun, "run_id" | "revision">) => post(`/api/collections/${encodeURIComponent(id)}/seen`, ack, { seen: false }),
};
