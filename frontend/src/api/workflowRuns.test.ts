import { beforeEach, expect, it, vi } from "vitest";
import { get, post } from "./base";
import { workflowRunsApi } from "./workflowRuns";

vi.mock("./base", () => ({ get: vi.fn(), post: vi.fn() }));

beforeEach(() => vi.resetAllMocks());

it("encodes run and step paths", () => {
  workflowRunsApi.inspect("run/a");
  workflowRunsApi.trace("run/a");
  workflowRunsApi.proof("run/a");
  workflowRunsApi.stop("run/a");
  workflowRunsApi.resume("run/a");
  workflowRunsApi.retry("run/a", "step/b");
  expect(get).toHaveBeenNthCalledWith(1, "/workflows/api/runs/run%2Fa/inspect", null);
  expect(get).toHaveBeenNthCalledWith(2, "/workflows/api/runs/run%2Fa/trace", null);
  expect(get).toHaveBeenNthCalledWith(3, "/workflows/api/runs/run%2Fa/proof", null);
  expect(post).toHaveBeenNthCalledWith(1, "/workflows/api/runs/run%2Fa/stop", {}, {});
  expect(post).toHaveBeenNthCalledWith(2, "/workflows/api/runs/run%2Fa/resume", {}, {});
  expect(post).toHaveBeenNthCalledWith(3, "/workflows/api/runs/run%2Fa/steps/step%2Fb/retry", {}, {});
});

it("consumes the server challenge once", async () => {
  const success = { ok: true };
  vi.mocked(post).mockResolvedValueOnce({ ok: true, data: { approval_token: "challenge" } } as never)
    .mockResolvedValueOnce(success as never);
  expect(await workflowRunsApi.approve("run", "step")).toBe(success);
  expect(post).toHaveBeenNthCalledWith(2, "/workflows/api/runs/run/steps/step/approve", { approval_token: "challenge" }, {});
});

it.each([{ ok: false }, { ok: true, data: {} }])("surfaces unavailable challenges", async (response) => {
  vi.mocked(post).mockResolvedValueOnce(response as never);
  expect((await workflowRunsApi.approve("run", "step")).ok).toBe(false);
  expect(post).toHaveBeenCalledTimes(1);
});

it("lists agents and accepts exactly the handoff that the run gave out", async () => {
  workflowRunsApi.agents();
  expect(get).toHaveBeenCalledWith("/agents/api/registry", { agents: [] });
  const handoff = { schema: "lattice.workflow.handoff.v1", sha256: "0", body: { goal: "주간 보고" } };
  const taken = { ok: true, data: { holder: "agent:executor" } };
  vi.mocked(post).mockResolvedValueOnce({ ok: true, data: { handoff } } as never).mockResolvedValueOnce(taken as never);
  expect(await workflowRunsApi.handOver("run/a", "agent:executor")).toBe(taken);
  expect(post).toHaveBeenNthCalledWith(1, "/workflows/api/runs/run%2Fa/handoff", { to_agent: "agent:executor" }, { handoff: null });
  expect(post).toHaveBeenNthCalledWith(2, "/workflows/api/handoffs/accept", { handoff, agent: "agent:executor" }, null);
});

it("does not accept anything when the run gave out no handoff", async () => {
  vi.mocked(post).mockResolvedValueOnce({ ok: false, error: "거부", data: { handoff: null } } as never);
  expect(await workflowRunsApi.handOver("run", "agent:reviewer")).toEqual({ ok: false, error: "거부", data: null });
  expect(post).toHaveBeenCalledTimes(1);
});
