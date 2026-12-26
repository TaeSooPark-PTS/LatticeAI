import { apiJson, post } from "./base";

export type StaleCopy = {
  workspace: string;
  derived_kind: "file" | "canvas" | string;
  derived_id: string;
  derived_title: string;
  place: string;
  source_id: string;
  source_title: string | null;
  state: "changed" | "superseded" | "missing" | string;
};

export type StaleCopies = { references: StaleCopy[]; total: number; version: number };

const WAIT_MS = 40_000;
const NONE: StaleCopies = { references: [], total: 0, version: 0 };

export const referencesApi = {
  stale: (after: number | null, signal?: AbortSignal) => apiJson<StaleCopies>("GET", "/knowledge-graph/references/stale", {
    shape: NONE,
    timeoutMs: WAIT_MS,
    ...(after === null ? {} : { query: { after } }),
    ...(signal ? { signal } : {}),
  }),
  keep: (copy: StaleCopy, version: number) => post("/knowledge-graph/references/keep", {
    kind: copy.derived_kind, document_id: copy.derived_id, source_id: copy.source_id, version,
  }, { kept: 0 }),
  forget: (copy: StaleCopy) => post("/knowledge-graph/references/forget", {
    kind: copy.derived_kind, document_id: copy.derived_id,
  }, { forgotten: false }),
};
