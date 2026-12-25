import { del, get, post, put } from "./base";
import type { components } from "./openapi";

type Schemas = components["schemas"];
export type ObservationOverview = Schemas["ObservationOverview"];
export type ObservationChange = Schemas["ObservationChange"];
export type ObservationItem = Schemas["ObservationItem"];
export type ObservationSource = ObservationItem["source"];
export type MemoryReviewItem = Schemas["MemoryReviewItem"];

const root = "/api/observation";
const reviews = "/api/memory-reviews";
const none = { reviews: [] as MemoryReviewItem[] };

export const observationApi = {
  overview: () => get<ObservationOverview>(root, {} as ObservationOverview),
  change: (change: ObservationChange) => put<ObservationOverview>(`${root}/settings`, change, {} as ObservationOverview),
  items: (q: string) => get<{ items: ObservationItem[] }>(`${root}/items`, { items: [] }, { q }),
  clear: () => del<{ deleted: number }>(`${root}/items`, { deleted: 0 }),
  forget: (id: number) => del<{ deleted: number }>(`${root}/items/${id}`, { deleted: 0 }),
};

export const memoryReviewsApi = {
  list: () => get(reviews, none),
  consolidate: () => post(`${reviews}/consolidate`, {}, none),
  decide: (id: string, decision: "approve" | "reject") => post(`${reviews}/${encodeURIComponent(id)}/${decision}`, {}, none),
};
