import { get, post } from "./base";

import type { components } from "./openapi";

export type Decision = components["schemas"]["DecisionRecord"];
export type DecisionInput = components["schemas"]["DecisionCreateRequest"];
export type DecisionOutcomeInput = components["schemas"]["DecisionOutcomeRequest"];
export type DecisionList = components["schemas"]["DecisionList"];
export type Comparator = components["schemas"]["DecisionTargetInput"]["comparator"];

const one = (id: string) => `/api/brain/decisions/${encodeURIComponent(id)}`;

export const decisionsApi = {
  list: () => get<DecisionList | null>("/api/brain/decisions", null),
  load: (id: string) => get<Decision | null>(one(id), null),
  record: (input: DecisionInput) => post<Decision | null>("/api/brain/decisions", input, null),
  report: (id: string, input: DecisionOutcomeInput) => post<Decision | null>(`${one(id)}/outcomes`, input, null),
};
