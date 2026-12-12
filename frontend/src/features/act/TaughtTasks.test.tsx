import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import { latticeApi } from "@/api/client";
import { TaughtTasks } from "./TaughtTasks";

function renderWithClient(node: React.ReactElement) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={queryClient}>{node}</QueryClientProvider>);
}

function mockSpecs(taskSpecs: Array<Record<string, unknown>> | undefined) {
  return vi.spyOn(latticeApi, "taskSpecs").mockResolvedValue({
    ok: true,
    status: 200,
    source: "live",
    data: taskSpecs === undefined ? undefined : { workspace_id: "personal", task_specs: taskSpecs },
  } as never);
}

const minutes = {
  spec_id: "spec-1",
  title: "Meeting minutes",
  skill_name: "meeting_minutes_spec1",
  active_revision: 2,
  latest_revision: 3,
};

const draft = {
  spec_id: "spec-2",
  title: "Invoice check",
  skill_name: "invoice_check_spec2",
  active_revision: null,
  latest_revision: 1,
};

afterEach(() => {
  vi.restoreAllMocks();
});

describe("TaughtTasks", () => {
  it("explains the empty state when nothing was taught or the host is unavailable", async () => {
    mockSpecs(undefined);
    renderWithClient(<TaughtTasks language="en" />);
    expect(await screen.findByText("No taught tasks yet.")).toBeTruthy();
  });

  it("lists active and draft task rules with their skill names", async () => {
    mockSpecs([minutes, draft]);
    renderWithClient(<TaughtTasks language="ko" />);
    const rows = await screen.findAllByTestId("taught-task");
    expect(rows).toHaveLength(2);
    expect(rows[0]!.textContent).toContain("활성 판 2");
    expect(rows[0]!.textContent).toContain("skill.meeting_minutes_spec1");
    expect(rows[1]!.textContent).toContain("초안 · 최신 판 1");
    expect(screen.getAllByRole("button", { name: /되돌리기/ })).toHaveLength(1);
  });

  it("rolls an active rule back and reports the outcome honestly", async () => {
    mockSpecs([minutes]);
    let release: (value: unknown) => void = () => undefined;
    const rollback = vi.spyOn(latticeApi, "rollbackTaskSpec").mockImplementationOnce(
      () => new Promise((resolve) => { release = resolve; }) as never,
    );
    renderWithClient(<TaughtTasks language="en" />);
    const button = await screen.findByRole("button", { name: /Roll back/ });
    await userEvent.click(button);
    expect(await screen.findByText("Rolling back...")).toBeTruthy();
    release({ ok: true, status: 200, source: "live", data: {} });
    expect(await screen.findByText("Rolled back to the previous active revision.")).toBeTruthy();
    expect(rollback).toHaveBeenCalledWith("spec-1");

    rollback.mockResolvedValueOnce({ ok: false, status: 400, source: "live", data: {}, error: "no earlier active revision" } as never);
    await userEvent.click(screen.getByRole("button", { name: /Roll back/ }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Could not roll back: no earlier active revision"));

    rollback.mockResolvedValueOnce({ ok: false, status: 503, source: "unavailable", data: {} } as never);
    await userEvent.click(screen.getByRole("button", { name: /Roll back/ }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("Could not roll back: 503"));
  });

  it("creates a new task spec draft with custom fields and handles errors", async () => {
    mockSpecs([]);
    const createSpy = vi.spyOn(latticeApi, "createTaskSpec")
      .mockResolvedValueOnce({ ok: false, status: 400, source: "live", error: "bad spec", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} } as never)
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: {} } as never)
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: { spec_id: "spec-new" } } as never);
    vi.spyOn(latticeApi, "getTaskSpec").mockResolvedValue({ ok: true, status: 200, source: "live", data: {} } as never);

    renderWithClient(<TaughtTasks language="en" />);
    await userEvent.click(await screen.findByTestId("taught-task-new-toggle"));
    expect(screen.getByTestId("task-spec-create-form")).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: "Add field" }));
    const fieldInputs = screen.getAllByPlaceholderText("Field name (e.g. owner)");
    fireEvent.change(fieldInputs[2]!, { target: { value: "budget" } });
    fireEvent.change(screen.getByLabelText("budget"), { target: { value: "amount" } });
    const unknownInputs = screen.getAllByPlaceholderText("Unknown value");
    fireEvent.change(unknownInputs[2]!, { target: { value: "" } });
    await userEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]!);
    await userEvent.click(screen.getAllByRole("button", { name: "Remove" })[0]!);

    fireEvent.change(screen.getByTestId("task-spec-title-input"), { target: { value: "Vendor Quotes" } });
    await userEvent.click(screen.getByTestId("task-spec-create-submit"));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("bad spec"));

    await userEvent.click(screen.getByTestId("task-spec-create-submit"));
    await waitFor(() => expect(screen.getByRole("status").textContent).toContain("500"));

    await userEvent.click(screen.getByTestId("task-spec-create-submit"));
    await waitFor(() => expect(screen.queryByTestId("task-spec-create-form")).toBeNull());

    await userEvent.click(screen.getByTestId("taught-task-new-toggle"));
    fireEvent.change(screen.getByTestId("task-spec-title-input"), { target: { value: "Vendor Quotes 2" } });
    await userEvent.click(screen.getByTestId("task-spec-create-submit"));
    await waitFor(() => expect(createSpy).toHaveBeenCalledTimes(4));
    expect(createSpy.mock.calls[3]![0].spec.goal).toBe("Vendor Quotes 2");
  });

  it("opens the task studio to draft corrections, run trials, and activate revisions", async () => {
    mockSpecs([draft]);
    vi.spyOn(latticeApi, "getTaskSpec").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        spec: draft,
        latest: {
          revision: 2,
          body: {
            fields: [
              { name: "owner", kind: "person", unknown_value: "미정" },
              { name: "amount", kind: "amount", unknown_value: "미정" },
            ],
            rules: [
              { id: "r1", field: "owner", text: "Require explicit assignment cue." },
              { id: "r2", field: null, text: "Always ground every claim." },
            ],
          },
        },
      },
    } as never);
    const correctSpy = vi.spyOn(latticeApi, "correctTaskSpec")
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 400, source: "live", error: "unknown field", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} } as never);
    const trialSpy = vi.spyOn(latticeApi, "trialTaskSpec")
      .mockResolvedValueOnce({ ok: true, data: { trial: { passed: false, cases: [{ passed: false, mismatches: ["amount needs review"], injection_flags: [] }] } } } as never)
      .mockResolvedValueOnce({ ok: true, data: { trial: { passed: true, cases: [{ passed: true, mismatches: [], injection_flags: [] }] } } } as never)
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: { trial_report: { passed: 1, total: 1, all_passed: true } } } as never)
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: undefined } as never)
      .mockResolvedValueOnce({ ok: false, status: 400, source: "live", error: "bad case", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 503, source: "unavailable", data: {} } as never);
    const activateSpy = vi.spyOn(latticeApi, "activateTaskSpec")
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 409, source: "live", error: "trial required", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} } as never);

    renderWithClient(<TaughtTasks language="en" />);
    await userEvent.click(await screen.findByTestId("taught-task-manage-spec-2"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio")).toBeTruthy());
    expect(screen.getByText("Require explicit assignment cue.")).toBeTruthy();

    fireEvent.change(screen.getByTestId("task-spec-field-select"), { target: { value: "amount" } });
    fireEvent.change(screen.getByTestId("task-spec-before"), { target: { value: "120만 원" } });
    fireEvent.change(screen.getByTestId("task-spec-after"), { target: { value: "1,200,000원" } });
    fireEvent.change(screen.getByTestId("task-spec-reason"), { target: { value: "Normalize units" } });
    await userEvent.click(screen.getByTestId("task-spec-correct-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("Correction saved"));
    await userEvent.click(screen.getByTestId("task-spec-correct-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("unknown field"));
    await userEvent.click(screen.getByTestId("task-spec-correct-submit"));
    await waitFor(() => expect(correctSpy).toHaveBeenCalledTimes(3));

    fireEvent.change(screen.getByTestId("task-spec-trial-source"), { target: { value: "Unit price is 1,200,000 KRW." } });
    fireEvent.change(screen.getByTestId("task-spec-trial-value"), { target: { value: "1,200,000" } });
    fireEvent.change(screen.getByTestId("task-spec-trial-evidence"), { target: { value: "Unit price is 1,200,000 KRW." } });
    fireEvent.change(screen.getByTestId("task-spec-trial-expected"), { target: { value: "1,200,000" } });
    expect(screen.getByTestId("last-correction").textContent).toContain("120만 원 → 1,200,000원");
    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await screen.findByText(/amount needs review/);
    expect(trialSpy.mock.calls[0]![1].cases[0]).toMatchObject({ example_id: "ui-trial-1" });
    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await screen.findByText(/Trial passed/);
    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("Trial passed"));

    fireEvent.change(screen.getByTestId("task-spec-trial-evidence"), { target: { value: "" } });
    fireEvent.change(screen.getByTestId("task-spec-trial-expected"), { target: { value: "" } });
    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("Trial failed"));

    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("bad case"));
    await userEvent.click(screen.getByTestId("task-spec-trial-submit"));
    await waitFor(() => expect(trialSpy).toHaveBeenCalledTimes(6));

    await userEvent.click(screen.getByTestId("task-spec-activate-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("Activated"));
    await userEvent.click(screen.getByTestId("task-spec-activate-submit"));
    await waitFor(() => expect(screen.getByTestId("task-spec-studio-feedback").textContent).toContain("trial required"));
    await userEvent.click(screen.getByTestId("task-spec-activate-submit"));
    await waitFor(() => expect(activateSpy).toHaveBeenCalledTimes(3));

    await userEvent.click(screen.getByTestId("taught-task-manage-spec-2"));
    expect(screen.queryByTestId("task-spec-studio")).toBeNull();
  });
});
