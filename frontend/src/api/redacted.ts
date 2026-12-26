import { get, post } from "./base";
import type { components } from "./openapi";

type Schemas = components["schemas"];
export type RedactedDocument = Schemas["RedactedDocument"];
export type RedactedShare = Schemas["RedactedShare"];
export type RedactedVerdict = Schemas["RedactedVerdict"];
export type RedactedMaking = Schemas["RedactedMakeRequest"];
type Listed = { id: string; filename?: string | null; title?: string | null };

const root = "/api/knowledge-graph/redacted";
const SLOW_MS = 120_000;

export const redactedApi = {
  documents: () => get("/knowledge-graph/documents", { documents: [] as Listed[] }, { limit: 200 }),
  read: (document_id: string, workspace_id: string) => post(`${root}/read`, { document_id, workspace_id }, {} as RedactedDocument, SLOW_MS),
  make: (making: RedactedMaking) => post(`${root}/make`, making, {} as RedactedShare, SLOW_MS),
  check: (share: unknown) => post(`${root}/check`, { share }, {} as RedactedVerdict, SLOW_MS),
};

export function saveAsFile(name: string, content: unknown) {
  const url = URL.createObjectURL(new Blob([JSON.stringify(content)], { type: "application/json" }));
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  URL.revokeObjectURL(url);
}
