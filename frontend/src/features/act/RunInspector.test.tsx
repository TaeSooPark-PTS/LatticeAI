import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import "@/i18n/workspace";
import { workflowRunsApi, type WorkflowInspection } from "@/api/workflowRuns";
import RunInspector from "./RunInspector";

vi.mock("@/api/workflowRuns", () => ({
  workflowRunsApi: {
    inspect: vi.fn(), trace: vi.fn(), proof: vi.fn(), stop: vi.fn(), resume: vi.fn(), approve: vi.fn(), retry: vi.fn(),
    agents: vi.fn(), handOver: vi.fn(),
  },
}));

const run: WorkflowInspection = {
  run_id: "run", durable_id: "run", status: "waiting_approval", updated_at: null,
  warning: "Saved checkpoint warning", receipt_count: 0, can_cancel: true, can_resume: true,
  can_hand_over: false, holder: null,
  steps: [{
    id: "step", kind: "tool", status: "waiting_approval", attempts: 0, manual_retries: 0, manual_retries_remaining: 3,
    started_at: null, finished_at: null, error: null, receipt_count: 0, brain_references: [],
    can_approve: true, can_retry: true,
  }],
};
const ok = { ok: true, status: 200, source: "live" } as const;
const fail = { ok: false, status: 503, source: "unavailable" } as const;

function mount() {
  const query = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const invalidations = vi.spyOn(query, "invalidateQueries");
  render(<QueryClientProvider client={query}><RunInspector runId="run" language="en" /></QueryClientProvider>);
  return invalidations;
}

beforeEach(() => vi.resetAllMocks());

it("shows loading and a missing run", async () => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({ ...fail, status: 404, data: null });
  mount();
  expect(screen.getByRole("status")).toBeTruthy();
  expect(await screen.findByText("Run not found.")).toBeTruthy();
});

it.each(["response", "empty", "exception"])("shows other unavailable runs (%s)", async (kind) => {
  const inspect = vi.mocked(workflowRunsApi.inspect);
  if (kind === "response") inspect.mockResolvedValue({ ...fail, data: null });
  else if (kind === "empty") inspect.mockResolvedValue({ ...ok, data: null });
  else inspect.mockRejectedValue(new Error("down"));
  mount();
  expect(await screen.findByText("Run details are unavailable.")).toBeTruthy();
});

it.each([
  ["Approve step", "approve", ["run", "step"]],
  ["Retry step (3 left)", "retry", ["run", "step"]],
  ["Stop", "stop", ["run"]],
  ["Continue run", "resume", ["run"]],
] as const)("handles %s and refetches the inspector and history", async (button, action, args) => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({ ...ok, data: { ...run, status: action === "stop" ? "running" : run.status } });
  vi.mocked(workflowRunsApi[action]).mockResolvedValue({ ...ok, data: {} });
  const invalidations = mount();
  await userEvent.click(await screen.findByRole("button", { name: button }));
  expect(workflowRunsApi[action]).toHaveBeenCalledWith(...args);
  await waitFor(() => expect(workflowRunsApi.inspect).toHaveBeenCalledTimes(2));
  expect(invalidations).toHaveBeenCalledWith({ queryKey: ["activityRuns"] });
  expect(screen.getByText("Saved checkpoint warning")).toBeTruthy();
});

it("checks the proof of this run", async () => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({ ...ok, data: run });
  vi.mocked(workflowRunsApi.proof).mockResolvedValue({ ...ok, data: {
    run_id: "run", intact: true, complete: true, steps: 1, unfinished: 0, unmet: 0, chain: { events: 2, head: "a" }, records: [],
  } });
  mount();
  await userEvent.click(await screen.findByRole("button", { name: "Check proof" }));
  expect(await screen.findByText(/All 1 steps/)).toBeTruthy();
  expect(workflowRunsApi.proof).toHaveBeenCalledWith("run");
});

it("downloads the trace and shows failures without changing controls", async () => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({
    ...ok, data: { ...run, warning: null, can_cancel: false, can_resume: false, steps: [] },
  });
  vi.mocked(workflowRunsApi.trace)
    .mockResolvedValueOnce({ ...ok, data: { ...run, schema_version: "lattice.workflow.trace.v2" } })
    .mockResolvedValueOnce({ ...fail, data: null })
    .mockResolvedValueOnce({ ...ok, data: null })
    .mockRejectedValueOnce(new Error("down"));
  Object.assign(URL, { createObjectURL: vi.fn(() => "blob:x"), revokeObjectURL: vi.fn() });
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);
  try {
    const invalidations = mount();
    const exportButton = await screen.findByRole("button", { name: "Export trace" });
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
    await userEvent.click(exportButton);
    expect(click).toHaveBeenCalledTimes(1);
    await userEvent.click(exportButton);
    expect(await screen.findByText("Could not complete this action.")).toBeTruthy();
    await userEvent.click(exportButton);
    await waitFor(() => expect(screen.queryByText("Could not complete this action.")).toBeNull());
    await userEvent.click(exportButton);
    expect(await screen.findByText("Could not complete this action.")).toBeTruthy();
    expect(invalidations).not.toHaveBeenCalled();
  } finally {
    click.mockRestore();
  }
});

it("replays a saved trace locally and highlights changed and missing steps", async () => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({ ...ok, data: run });
  mount();
  const label = await screen.findByText("Replay saved trace");
  await userEvent.click(label);
  const input = screen.getByLabelText("Replay saved trace");
  fireEvent.change(input, { target: { files: [] } });
  fireEvent.change(input, { target: { files: [new File([new Uint8Array(4194305)], "big.json")] } });
  expect(await screen.findByText(/Choose a trace/)).toBeVisible();
  const upload = (data: unknown) => fireEvent.change(input, { target: { files: [new File([JSON.stringify(data)], "trace.json")] } });
  const trace = { ...run, schema_version: "lattice.workflow.trace.v2" };
  upload({ ...trace, run_id: "different" });
  expect(await screen.findByText(/Choose a trace/)).toBeVisible();
  upload({ ...trace, steps: [run.steps[0], { ...run.steps[0], status: "pending" }, { ...run.steps[0], id: "gone" }] });
  expect(await screen.findByText(/→ waiting_approval/)).toBeVisible();
  expect(screen.getByText(/→ —/)).toBeVisible();
  const slider = screen.getByRole("slider");
  slider.focus();
  fireEvent.change(slider, { target: { value: "0" } });
  expect(screen.queryByText(/→ —/)).toBeNull();
  expect(workflowRunsApi.approve).not.toHaveBeenCalled();
});

it("offers a handoff for a waiting run, names the holder and refetches afterwards", async () => {
  vi.mocked(workflowRunsApi.inspect).mockResolvedValue({ ...ok, data: { ...run, can_hand_over: true, holder: "agent:planner" } });
  vi.mocked(workflowRunsApi.agents).mockResolvedValue({ ...ok, data: { agents: [{ id: "agent:executor", name: "Executor", enabled: true }] } });
  vi.mocked(workflowRunsApi.handOver).mockResolvedValue({
    ...ok, data: { run_id: "run", holder: "agent:executor", completed: [], remaining: ["step"] },
  });
  mount();
  expect(await screen.findByText("Held by: agent:planner")).toBeVisible();
  await userEvent.click(screen.getByText("Hand over to another agent"));
  await screen.findByRole("option", { name: "Executor" });
  await userEvent.click(screen.getByRole("button", { name: "Check and hand over" }));
  await waitFor(() => expect(workflowRunsApi.inspect).toHaveBeenCalledTimes(2));
});
