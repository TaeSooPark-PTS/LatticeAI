import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { HarnessRunHandlers, HarnessStatus } from "@/api/harness";
import { useActionableErrorStore } from "@/store/actionableErrorStore";
import { fail, ok, renderPage } from "@/test/renderPage";
import { HarnessPanel } from "./HarnessPanel";

const STATUS: HarnessStatus = {
  enabled: true,
  kill_switch: { engaged: false, reason: null, engagements: 0 },
  desktop_advice: [],
  tcc: { accessibility: "granted", screen_recording: "not_granted" },
  roles: [
    { role: "code_sandbox_worker", socket: "/d/ipc/c.sock", running: true, error: null },
    { role: "computer_use_agent", socket: "/d/ipc/u.sock", running: false, error: "x" },
  ],
  model_lanes: [],
  keychain_available: true,
  workspace_root: "/w",
};

describe("HarnessPanel", () => {
  beforeEach(() => vi.restoreAllMocks());

  it("streams a run into the timeline and links staged approvals to the review queue", async () => {
    const run = vi.fn(async (_body: unknown, handlers: HarnessRunHandlers) => {
      handlers.onRecord?.({ run_id: "r", sequence: 0, at_ms: 0, event: { event: "run_started" } });
      handlers.onRecord?.({ run_id: "r", sequence: 1, at_ms: 0, event: { event: "tool_call", tool: "edit_file", status: "staged" } });
      handlers.onOutcome?.({
        outcome: { run_id: "r", status: "needs_review", answer: "Proposed.", steps: 2, staged: [{ proposal_id: "p-1", tool: "edit_file", call_id: "c" }] },
        loop: { llm_calls: 2, parse_errors: 0, retries: 1 },
      });
      return { ok: true, status: 200 };
    });
    renderPage(<HarnessPanel />, { language: "en", api: { harnessStatus: ok(STATUS), harnessRun: run } });
    expect(await screen.findByText("code_sandbox_worker")).toBeTruthy();
    expect(screen.getByText("Kill switch off")).toBeTruthy();
    expect(screen.getByText("stopped")).toBeTruthy();
    expect(screen.getByText(/Screen recording: not_granted/)).toBeTruthy();
    const start = screen.getByRole("button", { name: "Start run" });
    expect(start.hasAttribute("disabled")).toBe(true);
    await userEvent.type(screen.getByLabelText("Task"), " edit notes ");
    await userEvent.click(screen.getByRole("button", { name: "Start run" }));
    expect(run.mock.calls[0]![0]).toEqual({ task: "edit notes" });
    expect(await screen.findByText("Needs review")).toBeTruthy();
    expect(screen.getByText("Proposed.")).toBeTruthy();
    expect(screen.getByText("2 model calls · 0 parse errors · 1 retries")).toBeTruthy();
    expect(screen.getByTestId("harness-record-1").textContent).toContain("edit_file · staged");
    expect(screen.getByText("edit_file is staged as proposal p-1")).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "Open the Review queue" }));
    expect(window.location.hash).toBe("#/review");
  });

  it("says what the desktop is missing", async () => {
    const advice = (message: string, ko: string) => ({
      code: "PolicyDenied", message, action: "retry", action_target: null, detail: null, error: message,
      recommended_models: [], remediation_steps: [], retryable: false, explanation: ko ? { key: message, en: message, ko } : null,
    });
    const status = { ...STATUS, desktop_advice: [advice("No portal.", "포털이 없습니다."), advice("Plain.", "")] } as unknown as HarnessStatus;
    renderPage(<HarnessPanel />, { language: "ko", api: { harnessStatus: ok(status) } });
    const list = await screen.findByRole("list", { name: "이 데스크톱에서 할 수 있는 일" });
    expect(list.textContent).toBe("포털이 없습니다.Plain.");
  });

  it("shows run failures, outcome errors and unknown statuses without a badge", async () => {
    const run = vi.fn()
      .mockResolvedValueOnce({ ok: false, status: 503, error: "no lane" })
      .mockResolvedValueOnce({ ok: false, status: 500 })
      .mockImplementationOnce(async (_body: unknown, handlers: HarnessRunHandlers) => {
        handlers.onOutcome?.({ error: "backend down", loop: {} });
        return { ok: true, status: 200 };
      })
      .mockImplementationOnce(async (_body: unknown, handlers: HarnessRunHandlers) => {
        handlers.onOutcome?.({ outcome: { run_id: "r", status: "mystery", answer: "", steps: 0 } });
        return { ok: true, status: 200 };
      });
    renderPage(<HarnessPanel />, { language: "en", api: { harnessStatus: ok(STATUS), harnessRun: run } });
    await userEvent.type(await screen.findByLabelText("Task"), "go");
    const start = () => userEvent.click(screen.getByRole("button", { name: "Start run" }));
    await start();
    expect((await screen.findByRole("alert")).textContent).toBe("The run could not start: no lane");
    await start();
    expect((await screen.findByRole("alert")).textContent).toBe("The run could not start: 500");
    await start();
    expect((await screen.findByRole("alert")).textContent).toBe("backend down");
    await start();
    await waitFor(() => expect(screen.getByTestId("harness-outcome")).toBeTruthy());
    expect(screen.queryByText("mystery")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("engages and releases the kill switch and blocks runs while engaged", async () => {
    let current: HarnessStatus = STATUS;
    const engaged: HarnessStatus = { ...STATUS, kill_switch: { engaged: true, reason: "stop", engagements: 1 } };
    const kill = vi.fn(async (engage: boolean) => {
      current = engage ? engaged : STATUS;
      return ok({ kill_switch: current.kill_switch });
    });
    renderPage(<HarnessPanel />, { language: "en", api: { harnessStatus: async () => ok(current), harnessKill: kill } });
    await screen.findByText("code_sandbox_worker");
    await userEvent.click(screen.getByRole("button", { name: "Stop everything" }));
    expect(kill).toHaveBeenCalledWith(true, "Stopped from the harness panel");
    expect(await screen.findByText("Kill switch engaged")).toBeTruthy();
    expect(screen.getByText("Release the kill switch before starting a run.")).toBeTruthy();
    await userEvent.type(screen.getByLabelText("Task"), "go");
    expect(screen.getByRole("button", { name: "Start run" }).hasAttribute("disabled")).toBe(true);
    await userEvent.click(screen.getByRole("button", { name: "Release the kill switch" }));
    expect(kill).toHaveBeenLastCalledWith(false, undefined);
  });

  it("disables the kill switch while the status is unavailable", async () => {
    renderPage(<HarnessPanel />, { language: "en", api: { harnessStatus: fail("off", null, 404) } });
    const button = await screen.findByRole("button", { name: "Stop everything" });
    expect(button.hasAttribute("disabled")).toBe(true);
    expect(screen.queryByText("Role servers")).toBeNull();
  });

  it("opens the ActionableErrorDialog store with a retry handler when harnessRun returns an actionable error", async () => {
    useActionableErrorStore.getState().clear();
    const run = vi.fn()
      .mockResolvedValueOnce({
        ok: false,
        status: 503,
        error: "Local model backend is offline",
        actionable: {
          code: "backend_offline",
          action: "reconnect_backend",
          message: "offline",
          remediation_steps: [],
          recommended_models: [],
          retryable: true,
        },
      })
      .mockResolvedValueOnce({ ok: true, status: 200 });
    renderPage(<HarnessPanel />, { language: "en", api: { harnessStatus: ok(STATUS), harnessRun: run } });
    await userEvent.type(await screen.findByLabelText("Task"), "retry me");
    await userEvent.click(screen.getByRole("button", { name: "Start run" }));
    await waitFor(() => {
      expect(useActionableErrorStore.getState().error?.code).toBe("backend_offline");
    });
    await useActionableErrorStore.getState().retry?.();
    expect(run).toHaveBeenCalledTimes(2);
    useActionableErrorStore.getState().clear();
  });
});
