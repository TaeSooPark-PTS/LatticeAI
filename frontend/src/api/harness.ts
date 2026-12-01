import { apiBase, friendlyCaughtError, get, post, workspaceHeaders } from "./base";
import { readEventStream } from "./eventStream";
import type { components } from "./openapi";

export type HarnessStatus = components["schemas"]["HarnessStatus"];
export type HarnessKillSwitch = components["schemas"]["HarnessKillSwitch"];
export type HarnessRunRequest = components["schemas"]["HarnessRunRequest"];
export type HarnessImageStatus = components["schemas"]["HarnessImageStatus"];
export type HarnessImageUpload = components["schemas"]["HarnessImageUpload"];
export type HarnessImageIndexResult = components["schemas"]["HarnessImageIndexResult"];
export type HarnessImageSearchRequest = components["schemas"]["HarnessImageSearchRequest"];
export type HarnessImageSearchResult = components["schemas"]["HarnessImageSearchResult"];
export type HarnessImageRemoveResult = components["schemas"]["HarnessImageRemoveResult"];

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

export type HarnessRunResult = { ok: boolean; status: number; error?: string };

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
  harnessKill: (engage: boolean, reason?: string) =>
    post<{ kill_switch: HarnessKillSwitch } | null>("/harness/kill", reason ? { engage, reason } : { engage }, null),
  harnessRun: streamHarnessRun,
  imageSearchStatus: () => get<HarnessImageStatus | null>("/harness/images/status", null),
  indexImages: (images: HarnessImageUpload[]) =>
    post<HarnessImageIndexResult | null>("/harness/images/index", { images }, null),
  searchImages: (request: HarnessImageSearchRequest) =>
    post<HarnessImageSearchResult | null>("/harness/images/search", request, null),
  removeImage: (id: string) => post<HarnessImageRemoveResult | null>("/harness/images/remove", { id }, null),
};
