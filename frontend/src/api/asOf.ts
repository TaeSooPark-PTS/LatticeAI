import { post } from "./base";
import type { components } from "./openapi";

export type AsOfQuestion = components["schemas"]["AsOfQuestion"];
export type AsOfAnswer = components["schemas"]["AsOfAnswer"];
export type AsOfFact = components["schemas"]["AsOfFact"];
export type AsOfLeftOut = components["schemas"]["AsOfLeftOut"];

export const asOfApi = {
  ask: (input: AsOfQuestion) => post<AsOfAnswer | null>("/api/brain/as-of/ask", input, null),
};
