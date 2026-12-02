import { apiBase, friendlyCaughtError, get, post, workspaceHeaders } from "./base";
import { extractActionableError, localizeActionableBody, type ActionableError } from "./actionable";
import { readEventStream } from "./eventStream";
import type { components } from "./openapi";
import { useAppStore } from "@/store/appStore";

export type HarnessStatus = components["schemas"]["HarnessStatus"];
export type HarnessKillSwitch = components["schemas"]["HarnessKillSwitch"];
export type HarnessRunRequest = components["schemas"]["HarnessRunRequest"];
export type HarnessImageStatus = components["schemas"]["HarnessImageStatus"];
export type HarnessImageUpload = components["schemas"]["HarnessImageUpload"];
export type HarnessImageIndexResult = components["schemas"]["HarnessImageIndexResult"];
export type HarnessImageSearchRequest = components["schemas"]["HarnessImageSearchRequest"];
export type HarnessImageSearchResult = components["schemas"]["HarnessImageSearchResult"];
export type HarnessImageRemoveResult = components["schemas"]["HarnessImageRemoveResult"];
export type HarnessCaptionRequest = components["schemas"]["HarnessCaptionRequest"];
export type HarnessCaptionResult = components["schemas"]["HarnessCaptionResult"];
export type HarnessGenerateRequest = components["schemas"]["HarnessGenerateRequest"];
export type HarnessGenerateResult = components["schemas"]["HarnessGenerateResult"];
export type HarnessMediaStatus = components["schemas"]["HarnessMediaStatus"];
export type HarnessModalities = components["schemas"]["HarnessModalities"];
export type HarnessRecommendedModels = components["schemas"]["HarnessRecommendedModels"];
export type HarnessModelSetupRequest = components["schemas"]["HarnessModelSetupRequest"];
export type HarnessModelSetupResult = components["schemas"]["HarnessModelSetupResult"];
export type HarnessSetupAccepted = components["schemas"]["HarnessSetupAccepted"];
export type HarnessSetupProgress = components["schemas"]["HarnessSetupProgress"];
export type HarnessSetupCancelResult = components["schemas"]["HarnessSetupCancelResult"];
export type HarnessEngineId = components["schemas"]["HarnessEngineId"];
export type HarnessEngineState = components["schemas"]["HarnessEngineState"];
export type HarnessEngineHosting = components["schemas"]["HarnessEngineHosting"];
export type HarnessEngineMemory = components["schemas"]["HarnessEngineMemory"];
export type HarnessEngineStatus = components["schemas"]["HarnessEngineStatus"];
export type HarnessEnginesReport = components["schemas"]["HarnessEnginesReport"];
export type HarnessEngineCommandResponse = components["schemas"]["HarnessEngineCommandResponse"];

export type HarnessRecord = {
  run_id: string;
  sequence: number;
  at_ms: number;
  event: { event: string } & Record<string, unknown>;
};

export type HarnessStaged = { proposal_id: string; tool: string; call_id: string };

export type HarnessOutcomeFrame = {
  outcome?: {
    run_id: string;
    status: string;
    answer: string;
    steps: number;
    stop_reason?: string | null;
    staged?: HarnessStaged[];
  };
  loop?: Record<string, unknown>;
  error?: string;
};

export type HarnessRunHandlers = {
  onRecord?: (record: HarnessRecord) => void;
  onOutcome?: (frame: HarnessOutcomeFrame) => void;
  signal?: AbortSignal;
};

export type HarnessRunResult = {
  ok: boolean;
  status: number;
  error?: string;
  actionable?: ActionableError;
};

export async function streamHarnessRun(
  body: HarnessRunRequest,
  handlers: HarnessRunHandlers = {},
): Promise<HarnessRunResult> {
  try {
    const base = await apiBase();
    const res = await fetch(`${base}/harness/run`, {
      method: "POST",
      credentials: "include",
      signal: handlers.signal,
      headers: {
        "Content-Type": "application/json",
        Accept: "text/event-stream",
        ...workspaceHeaders(),
      } satisfies HeadersInit,
      body: JSON.stringify(body),
    });
    if (!res.ok || !res.body) {
      const payload = (await res.json().catch(() => null)) as { detail?: unknown; error?: unknown } | null;
      const actionable = extractActionableError(payload);
      if (actionable) {
        const language = useAppStore.getState().language;
        return {
          ok: false,
          status: res.status,
          error: localizeActionableBody(actionable, language),
          actionable,
        };
      }
      return { ok: false, status: res.status, error: String(payload?.detail || payload?.error || res.status) };
    }
    for await (const frame of readEventStream(res.body)) {
      if (!frame.data) continue;
      if (frame.event === "trajectory") handlers.onRecord?.(frame.data as HarnessRecord);
      if (frame.event === "outcome") handlers.onOutcome?.(frame.data as HarnessOutcomeFrame);
    }
    return { ok: true, status: res.status };
  } catch (err) {
    return { ok: false, status: 0, error: friendlyCaughtError(err, String(err)) };
  }
}

export const harnessApi = {
  harnessStatus: () => get<HarnessStatus | null>("/harness/status", null),
  harnessEngines: () => get<HarnessEnginesReport | null>("/harness/engines", null),
  harnessEngineCommand: (engine: HarnessEngineId, command: "on" | "off") =>
    post<HarnessEngineCommandResponse | null>(`/harness/engines/${engine}/${command}`, {}, null),
  harnessKill: (engage: boolean, reason?: string) =>
    post<{ kill_switch: HarnessKillSwitch } | null>("/harness/kill", reason ? { engage, reason } : { engage }, null),
  harnessRun: streamHarnessRun,
  imageSearchStatus: () => get<HarnessImageStatus | null>("/harness/images/status", null),
  indexImages: (images: HarnessImageUpload[]) =>
    post<HarnessImageIndexResult | null>("/harness/images/index", { images }, null),
  searchImages: (request: HarnessImageSearchRequest) =>
    post<HarnessImageSearchResult | null>("/harness/images/search", request, null),
  removeImage: (id: string) => post<HarnessImageRemoveResult | null>("/harness/images/remove", { id }, null),
  captionStatus: () => get<HarnessMediaStatus | null>("/harness/images/caption/status", null),
  captionImage: (request: HarnessCaptionRequest) =>
    post<HarnessCaptionResult | null>("/harness/images/caption", request, null, 120_000),
  generateStatus: () => get<HarnessMediaStatus | null>("/harness/images/generate/status", null),
  generateImage: (request: HarnessGenerateRequest) =>
    post<HarnessGenerateResult | null>("/harness/images/generate", request, null, 180_000),
  modalities: () => get<HarnessModalities | null>("/harness/modalities", null),
  recommendedModels: (kind?: string) =>
    get<HarnessRecommendedModels | null>("/harness/models/recommended", null, kind ? { kind } : undefined),
  setupModel: (request: HarnessModelSetupRequest) =>
    post<HarnessSetupAccepted | HarnessModelSetupResult | null>("/harness/models/setup", request, null, 60_000),
  setupProgress: (name?: string) =>
    get<HarnessSetupProgress | null>("/harness/models/setup/progress", null, name ? { name } : undefined),
  cancelModelSetup: (name: string) =>
    post<HarnessSetupCancelResult | null>("/harness/models/setup/cancel", { name }, null),
};
