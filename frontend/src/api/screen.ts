import { apiJson, del, get, post } from "./base";
import type { components } from "./openapi";

type Schemas = components["schemas"];
export type ScreenView = Schemas["ScreenView"];
export type ScreenMacro = Schemas["ScreenMacro"];
export type ScreenStep = Schemas["ScreenStep"];
export type KeptMacro = Schemas["ScreenMacroKept"];
export type MacroReport = Schemas["ScreenMacroReport"];
export type ScreenAnswer = Schemas["ScreenAnswer"];
export type ScreenEvidence = Schemas["ScreenEvidence"];
export type ScreenTimeline = Schemas["ScreenTimeline"];

export const HELD_MS = 20_000;
export const TO_FRONT_MS = 10_000;
const ANSWER_MS = 180_000;
const RUN_MS = 900_000;

export const idle: ScreenView = {
  capture: false, control: false, microphone: false, watching: false, listening_first: false, running: false, recording: null, stopped: null,
};
const nothingRan: MacroReport = { finished: false, steps: [], stopped: null, looks: 0 };
const nothingSaid: ScreenAnswer = { answer: "", evidence: [], app: null, title: null, read: 0, left_out: 0, hidden: 0, picture: null };

export const screenApi = {
  view: (after?: number, signal?: AbortSignal) =>
    apiJson<ScreenView>("GET", "/api/screen/state", {
      query: after === undefined ? {} : { after, wait_ms: HELD_MS }, shape: idle, timeoutMs: HELD_MS + 10_000, signal,
    }),
  stop: () => post("/api/screen/stop", {}, idle),
  goOn: () => post("/api/screen/resume", {}, idle),
  macros: () => get<Schemas["ScreenMacroList"]>("/api/screen/macros", { macros: [] }),
  forget: (id: string) => del(`/api/screen/macros/${encodeURIComponent(id)}`, {}),
  run: (id: string, parameters: Record<string, string>) =>
    post(`/api/screen/macros/${encodeURIComponent(id)}/run`, { parameters, wait_ms: TO_FRONT_MS }, nothingRan, RUN_MS),
  record: (name: string) => post("/api/screen/recording", { name }, {}),
  cancel: () => del("/api/screen/recording", {}),
  finish: () => post("/api/screen/recording/finish", {}, { skipped: [] } as Pick<Schemas["ScreenRecorded"], "skipped">),
  timeline: (minutes: number) => get<ScreenTimeline>("/api/screen/timeline", { items: [], noticing: false }, { minutes }),
  ask: (question: string, look: boolean, minutes: number) =>
    post("/api/screen/ask", { question, look, minutes, wait_ms: TO_FRONT_MS }, nothingSaid, ANSWER_MS),
  pointOut: (app: string, texts: string[]) =>
    post("/api/screen/point-out", { app, texts, wait_ms: TO_FRONT_MS }, { shown: 0 }, 2 * TO_FRONT_MS),
};
