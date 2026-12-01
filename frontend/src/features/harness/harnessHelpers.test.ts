import { expect, it } from "vitest";
import type { HarnessRecord } from "@/api/harness";
import { harnessEnabled, loopNumbers, outcomeTone, recordDetail } from "./harnessHelpers";

const record = (event: Record<string, unknown>): HarnessRecord => ({
  run_id: "r", sequence: 0, at_ms: 0, event: event as HarnessRecord["event"],
});

it("reads the flag only from a successful status with enabled true", () => {
  expect(harnessEnabled(undefined)).toBe(false);
  expect(harnessEnabled({ ok: false, status: 404, data: null, source: "unavailable" })).toBe(false);
  expect(harnessEnabled({ ok: true, status: 200, data: null, source: "live" })).toBe(false);
  expect(harnessEnabled({ ok: true, status: 200, data: { enabled: true } as never, source: "live" })).toBe(true);
});

it("summarises every trajectory event kind from its own fields", () => {
  expect(recordDetail(record({ event: "routed", decision: { model: "m", mode: "react" } }))).toBe("m · react");
  expect(recordDetail(record({ event: "routed" }))).toBe("");
  expect(recordDetail(record({ event: "model_call", model: "m", mode: "native_tools", latency_ms: 5 }))).toBe("m · native_tools · 5 ms");
  expect(recordDetail(record({ event: "tool_call", tool: "edit_file", status: "staged" }))).toBe("edit_file · staged");
  expect(recordDetail(record({ event: "policy_decision", action: "a", decision: "allow", rule: "" }))).toBe("a · allow");
  expect(recordDetail(record({ event: "breaker", action: "abort", failures: 5 }))).toBe("abort · 5");
  expect(recordDetail(record({ event: "verification", verdict: "pass" }))).toBe("pass");
  expect(recordDetail(record({ event: "computer_step", report: { blocked: "kill switch engaged", app_bundle_id: "" } }))).toBe("kill switch engaged");
  expect(recordDetail(record({ event: "computer_step", report: { blocked: null, app_bundle_id: "com.x" } }))).toBe("com.x");
  expect(recordDetail(record({ event: "computer_step" }))).toBe("");
  expect(recordDetail(record({ event: "run_finished", status: "succeeded", steps: 2, ok: true }))).toBe("succeeded · 2");
  expect(recordDetail(record({ event: "run_finished", status: true, steps: { n: 1 } }))).toBe("true");
  expect(recordDetail(record({ event: "run_started", task: "t" }))).toBe("");
});

it("maps outcome tones and loop counters", () => {
  expect(outcomeTone("succeeded")).toBe("success");
  expect(outcomeTone("needs_review")).toBe("warning");
  expect(outcomeTone("failed")).toBe("danger");
  expect(outcomeTone("aborted")).toBe("danger");
  expect(outcomeTone("cancelled")).toBe("muted");
  expect(outcomeTone(undefined)).toBe("muted");
  expect(loopNumbers({ loop: { llm_calls: 2, parse_errors: 1, retries: "x" } })).toEqual({ calls: 2, errors: 1, retries: 0 });
  expect(loopNumbers({})).toEqual({ calls: 0, errors: 0, retries: 0 });
});
