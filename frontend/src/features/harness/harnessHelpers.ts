import type { HarnessOutcomeFrame, HarnessRecord, HarnessStatus } from "@/api/harness";
import type { ApiResult } from "@/api/base";

export const HARNESS_STATUS_KEY = ["harnessStatus"];

export const OUTCOME_STATUSES = ["succeeded", "failed", "needs_review", "aborted", "cancelled"];

export function harnessEnabled(result: ApiResult<HarnessStatus | null> | undefined): boolean {
  return Boolean(result?.ok && result.data?.enabled === true);
}

function text(value: unknown): string {
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return "";
}

export function recordDetail(record: HarnessRecord): string {
  const event = record.event;
  switch (event.event) {
    case "routed": {
      const decision = (event.decision || {}) as Record<string, unknown>;
      return [text(decision.model), text(decision.mode)].filter(Boolean).join(" · ");
    }
    case "model_call":
      return [text(event.model), text(event.mode), `${text(event.latency_ms)} ms`].filter(Boolean).join(" · ");
    case "tool_call":
      return [text(event.tool), text(event.status)].filter(Boolean).join(" · ");
    case "policy_decision":
      return [text(event.action), text(event.decision), text(event.rule)].filter(Boolean).join(" · ");
    case "breaker":
      return [text(event.action), text(event.failures)].filter(Boolean).join(" · ");
    case "verification":
      return text(event.verdict);
    case "computer_step": {
      const report = (event.report || {}) as Record<string, unknown>;
      return text(report.blocked) || text(report.app_bundle_id);
    }
    case "run_finished":
      return [text(event.status), text(event.steps)].filter(Boolean).join(" · ");
    default:
      return "";
  }
}

export function outcomeTone(status: string | undefined): "success" | "warning" | "danger" | "muted" {
  if (status === "succeeded") return "success";
  if (status === "needs_review") return "warning";
  if (status === "failed" || status === "aborted") return "danger";
  return "muted";
}

export function loopNumbers(frame: HarnessOutcomeFrame) {
  const loop = frame.loop || {};
  const count = (key: string) => (typeof loop[key] === "number" ? (loop[key] as number) : 0);
  return { calls: count("llm_calls"), errors: count("parse_errors"), retries: count("retries") };
}
