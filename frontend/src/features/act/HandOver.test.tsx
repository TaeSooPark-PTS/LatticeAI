import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, it, vi } from "vitest";
import "@/i18n/workspace";
import { workflowRunsApi } from "@/api/workflowRuns";
import { HandOver } from "./HandOver";

vi.mock("@/api/workflowRuns", () => ({ workflowRunsApi: { agents: vi.fn(), handOver: vi.fn() } }));

const ok = { ok: true, status: 200, source: "live" } as const;
const agents = [
  { id: "agent:planner", name: "Planner", enabled: true },
  { id: "agent:executor", name: "Executor", enabled: true },
  { id: "agent:off", name: "꺼진 에이전트", enabled: false },
];

function mount(language: "ko" | "en", holder: string | null = null) {
  const onDone = vi.fn();
  const query = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={query}>
      <HandOver runId="run" holder={holder} language={language} onDone={onDone} />
    </QueryClientProvider>,
  );
  return onDone;
}

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(workflowRunsApi.agents).mockResolvedValue({ ...ok, data: { agents } });
});

it("hands the run to the chosen agent and says what is left", async () => {
  vi.mocked(workflowRunsApi.handOver).mockResolvedValue({
    ...ok, data: { run_id: "run", holder: "agent:executor", completed: ["a", "b"], remaining: ["c"] },
  });
  const onDone = mount("ko");
  await userEvent.click(screen.getByText("다른 에이전트에게 넘기기"));
  await screen.findByRole("option", { name: "Executor" });
  expect(screen.queryByRole("option", { name: "꺼진 에이전트" })).toBeNull();
  await userEvent.selectOptions(screen.getByLabelText("맡을 에이전트"), "agent:executor");
  await userEvent.click(screen.getByRole("button", { name: "확인하고 넘기기" }));
  expect(workflowRunsApi.handOver).toHaveBeenCalledWith("run", "agent:executor");
  expect(await screen.findByText(/끝난 단계 2개는 그대로 두고 1개가 남았습니다/)).toBeVisible();
  expect(onDone).toHaveBeenCalled();
});

it("shows why a handoff was refused and leaves out the current holder", async () => {
  vi.mocked(workflowRunsApi.handOver)
    .mockResolvedValueOnce({ ok: false, status: 409, source: "live", error: "This agent can only read.", data: null })
    .mockRejectedValueOnce(new Error("down"));
  mount("en", "agent:executor");
  await userEvent.click(screen.getByText("Hand over to another agent"));
  await screen.findByRole("option", { name: "Planner" });
  expect(screen.queryByRole("option", { name: "Executor" })).toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Check and hand over" }));
  expect(await screen.findByText("This agent can only read.")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Check and hand over" }));
  await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Could not hand over this run."));
});

it("cannot hand over without an agent", async () => {
  vi.mocked(workflowRunsApi.agents).mockResolvedValue({ ...ok, data: { agents: [] } });
  mount("ko");
  await userEvent.click(screen.getByText("다른 에이전트에게 넘기기"));
  expect(screen.getByRole("button", { name: "확인하고 넘기기" })).toBeDisabled();
});
