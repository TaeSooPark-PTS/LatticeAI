import { apiJson } from "./base";

export const museId = "llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF";

export type FitRequest = {
  model_id: string;
  engine?: string;
  workload?: string;
  preference?: string;
  min_context_tokens?: number;
  pressure_level?: number;
};

export type ModelFit = {
  plan: { context_tokens: number };
  selection: { model_id: string; context_cap_tokens: number };
  speculative: { engine_supports_dflash2: boolean; drafter_available: boolean };
  multimodal: { status: string };
  memory: { weights_bytes: number; drafter_bytes: number; kv_bytes: number; headroom_bytes: number };
  engine: { kind: string };
};

export const checkModelFit = (body: FitRequest, signal?: AbortSignal) =>
  apiJson("POST", "/models/fit", { body, signal, shape: {} as ModelFit });
