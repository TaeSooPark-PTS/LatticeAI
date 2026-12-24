import { get, post } from "./base";

import type { components } from "./openapi";

export type Decision = components["schemas"]["DecisionRecord"];
export type DecisionInput = components["schemas"]["DecisionCreateRequest"];
export type DecisionOutcomeInput = components["schemas"]["DecisionOutcomeRequest"];
export type DecisionList = components["schemas"]["DecisionList"];
export type Calibration = components["schemas"]["Calibration"];
export type CalibrationScope = Calibration["scope"];
export type Branch = components["schemas"]["WhatIfBranch"];
export type BranchInput = components["schemas"]["WhatIfBranchRequest"];
export type BranchOutcome = components["schemas"]["WhatIfOutcome"];
export type BranchView = components["schemas"]["WhatIfBranchView"];
export type SavedBranch = components["schemas"]["WhatIfSavedBranch"];
export type Comparator = components["schemas"]["DecisionTargetInput"]["comparator"];

const one = (id: string) => `/api/brain/decisions/${encodeURIComponent(id)}`;

export const decisionsApi = {
  list: () => get<DecisionList | null>("/api/brain/decisions", null),
  calibration: (scope: CalibrationScope) => get<Calibration | null>("/api/brain/calibration", null, { scope }),
  load: (id: string) => get<Decision | null>(one(id), null),
  record: (input: DecisionInput) => post<Decision | null>("/api/brain/decisions", input, null),
  report: (id: string, input: DecisionOutcomeInput) => post<Decision | null>(`${one(id)}/outcomes`, input, null),
};

const BRANCHES = "/api/brain/whatif/branches";

export const branchesApi = {
  list: () => get<{ branches: SavedBranch[] }>(BRANCHES, { branches: [] }),
  load: (id: string) => get<BranchView | null>(`${BRANCHES}/${encodeURIComponent(id)}`, null),
  simulate: (input: BranchInput) => post<BranchOutcome | null>(`${BRANCHES}/simulate`, input, null),
  save: (input: BranchInput) => post<BranchView | null>(BRANCHES, input, null),
};
