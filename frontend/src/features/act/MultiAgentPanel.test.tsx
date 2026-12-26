import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as baseApi from "@/api/base";
import { MultiAgentPanel } from "./MultiAgentPanel";
import { BlackboardView } from "./BlackboardView";

describe("MultiAgentPanel & BlackboardView", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("renders blackboard artifacts, conflicts, and runs/stops multi-agent team", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const getSpy = vi.spyOn(baseApi, "get").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        runs: [
          {
            run_id: "ma-1",
            goal: "Ship v15",
            status: "running",
            roles: [
              { role: "researcher", status: "completed" },
              { role: "verifier", status: "failed" },
            ],
            blackboard: [{ artifact_id: "art-1", author_role: "researcher", kind: "note", content: { summary: "Found HNSW" } }],
            conflicts: [
              {
                conflict_id: "c-1",
                claim_a: "10ms",
                claim_b: "12ms",
                resolution: "10ms",
                rationale: "Median",
              },
            ],
            final_answer: "Ready to ship",
          },
        ],
      },
    } as never);
    const postSpy = vi.spyOn(baseApi, "post").mockResolvedValue({
      ok: true,
      status: 202,
      source: "live",
      data: { run_id: "ma-2" },
    } as never);

    render(
      <QueryClientProvider client={qc}>
        <MultiAgentPanel language="en" />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(screen.getByTestId("multi-agent-blackboard")).toBeTruthy());
    expect(screen.getByText(/Median/)).toBeTruthy();
    expect(screen.getByText(/Found HNSW/)).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: "builder" }));
    await userEvent.click(screen.getByRole("button", { name: "builder" }));
    await userEvent.type(screen.getByPlaceholderText(/Describe a multi-step goal/), "Audit runtime");
    await userEvent.type(screen.getByPlaceholderText(/Reference passage/), "Evidence");
    await userEvent.click(screen.getByRole("button", { name: "Start multi-agent run" }));
    expect(postSpy).toHaveBeenCalledWith(
      "/agents/api/multi-agent/run",
      { goal: "Audit runtime", source_text: "Evidence", roles: expect.any(Array) },
      {},
    );

    await userEvent.click(screen.getByRole("button", { name: "Stop run" }));
    expect(postSpy).toHaveBeenCalledWith("/agents/api/multi-agent/runs/ma-1/stop", {}, {});
    expect(getSpy).toHaveBeenCalled();
  });

  it("renders minimal blackboard without artifacts or conflicts", () => {
    render(
      <BlackboardView
        language="ko"
        run={{
          run_id: "ma-empty",
          goal: "Minimal run",
          verification: { verdict: "verified", reasons: [], evidence: ["source:abc"] },
          status: "completed",
          roles: [{ role: "planner", status: "pending" }],
          blackboard: [],
          conflicts: [],
          final_answer: null,
        }}
      />,
    );
    expect(screen.getByTestId("multi-agent-blackboard")).toBeTruthy();
    expect(screen.getByText("출처로 확인됨")).toBeVisible();

    render(
      <BlackboardView
        language="ko"
        run={{
          run_id: "ma-conflicts",
          goal: "Conflict run",
          review_reason: "Evidence conflict",
          status: "needs_review",
          roles: [{ role: "planner", status: "pending", mode: "mock" }],
          blackboard: [],
          conflicts: [{ conflict_id: "c-2", claim_a: "A", claim_b: "B", resolution: "A" }],
          handoffs: [{ from: "researcher", to: "planner", sha256: "0123456789abcdef" }],
          final_answer: null,
        }}
      />,
    );
    expect(screen.getByText("Evidence conflict")).toBeTruthy();
    expect(screen.getByText(/planner: pending · mock/)).toBeTruthy();
    expect(screen.getByText(/A ↔ B/)).toBeTruthy();
    expect(screen.getByText("확인된 인계 1건")).toBeVisible();
    expect(screen.getByText("0123456789ab")).toBeTruthy();
  });

  it("handles SSE stream override and prevents deselecting the final role", async () => {
    class MockES {
      listeners = new Map<string, (ev: MessageEvent) => void>();
      onopen: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onmessage: ((ev: MessageEvent) => void) | null = null;
      constructor(_url: string) {
        MockES.latest = this;
      }
      addEventListener(name: string, fn: (ev: MessageEvent) => void) {
        this.listeners.set(name, fn);
      }
      removeEventListener(name: string) {
        this.listeners.delete(name);
      }
      close() {}
      static latest: MockES | null = null;
    }
    vi.stubGlobal("EventSource", MockES);
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.spyOn(baseApi, "get").mockResolvedValue({ ok: true, status: 200, source: "live", data: { runs: [] } } as never);
    vi.spyOn(baseApi, "post")
      .mockResolvedValueOnce({ ok: false, status: 500, source: "live", data: {} } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 202,
        source: "live",
        data: {},
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 202,
        source: "live",
        data: { run: { run_id: "ma-fallback", goal: "g", status: "pending", roles: [], blackboard: [], conflicts: [] } },
      } as never);

    render(
      <QueryClientProvider client={qc}>
        <MultiAgentPanel language="en" />
      </QueryClientProvider>,
    );

    for (const r of ["researcher", "planner", "builder", "reviewer"]) {
      await userEvent.click(screen.getByRole("button", { name: r }));
    }
    await userEvent.click(screen.getByRole("button", { name: "verifier" }));

    await userEvent.type(screen.getByPlaceholderText(/Describe a multi-step goal/), "Goal 1");
    await userEvent.click(screen.getByRole("button", { name: "Start multi-agent run" }));
    await userEvent.click(screen.getByRole("button", { name: "Start multi-agent run" }));
    await userEvent.click(screen.getByRole("button", { name: "Start multi-agent run" }));

    await waitFor(() => expect(MockES.latest).toBeTruthy());
    MockES.latest!.onopen?.();
    MockES.latest!.listeners.get("snapshot")?.({
      data: JSON.stringify({
        run_id: "ma-fallback",
        goal: "Streamed",
        status: "completed",
        roles: [{ role: "verifier", status: "completed" }],
        blackboard: [],
        conflicts: [],
      }),
    } as MessageEvent);
    await waitFor(() => expect(screen.getByText("Live stream connected")).toBeTruthy());
    expect(screen.getByText("Streamed")).toBeTruthy();
  });
});
