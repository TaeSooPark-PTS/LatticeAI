import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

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
    expect(screen.getAllByRole("button")).toHaveLength(1);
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
});
