import { get, post } from "./base";

import type { components } from "./openapi";

export type WorkflowStep = components["schemas"]["WorkflowStepInspection"];
export type WorkflowInspection = components["schemas"]["WorkflowRunInspection"];
type WorkflowTrace = components["schemas"]["WorkflowRunTrace"];

function runPath(id: string) {
  return `/workflows/api/runs/${encodeURIComponent(id)}`;
}

function stepPath(id: string, step: string) {
  return `${runPath(id)}/steps/${encodeURIComponent(step)}`;
}

export const workflowRunsApi = {
  inspect: (id: string) => get<WorkflowInspection | null>(`${runPath(id)}/inspect`, null),
  trace: (id: string) => get<WorkflowTrace | null>(`${runPath(id)}/trace`, null),
  stop: (id: string) => post(`${runPath(id)}/stop`, {}, {}),
  resume: (id: string) => post(`${runPath(id)}/resume`, {}, {}),
  retry: (id: string, step: string) => post(`${stepPath(id, step)}/retry`, {}, {}),
  approve: async (id: string, step: string) => {
    const url = `${stepPath(id, step)}/approve`;
    const challenge = await post(url, {}, { approval_token: "" });
    if (!challenge.ok || !challenge.data.approval_token) return { ...challenge, ok: false };
    return post(url, { approval_token: challenge.data.approval_token }, {});
  },
};
