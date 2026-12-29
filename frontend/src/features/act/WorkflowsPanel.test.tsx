import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("reactflow", () => ({
  __esModule: true,
  default: ({
    children,
    nodes,
    onNodeClick,
    onConnect,
  }: {
    children?: React.ReactNode;
    nodes?: Array<{ id: string; position: { x: number; y: number }; data: Record<string, unknown> }>;
    onNodeClick?: (evt: unknown, node: unknown) => void;
    onConnect?: (conn: { source?: string; target?: string }) => void;
  }) => (
    <div data-testid="reactflow-stub">
      {(nodes || []).map((n) => (
        <button key={n.id} type="button" onClick={() => onNodeClick?.({}, n)}>
          {String(n.data?.label || n.id)}
        </button>
      ))}
      <button type="button" onClick={() => onConnect?.({ source: "n1", target: "n2" })}>
        connect-edge
      </button>
      <button type="button" onClick={() => onConnect?.({ source: "n1", target: "n1" })}>
        connect-self
      </button>
      <button type="button" onClick={() => onConnect?.({})}>
        connect-empty
      </button>
      {children}
    </div>
  ),
  Background: () => <div />,
  Controls: () => <div />,
}));

import { latticeApi } from "@/api/client";
import { useAppStore } from "@/store/appStore";
import { WorkflowsPanel } from "./WorkflowsPanel";

describe("WorkflowsPanel interactive DAG studio", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("supports workflow selection, step add/edit/connect/remove, and graph save", async () => {
    useAppStore.setState({ mode: "advanced", language: "en" });
    vi.stubGlobal("EventSource", class {
      onopen: (() => void) | null = null;
      onerror: (() => void) | null = null;
      onmessage: ((e: MessageEvent) => void) | null = null;
      constructor() {
        queueMicrotask(() => this.onopen?.());
      }
      addEventListener() {}
      removeEventListener() {}
      close() {}
    });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.spyOn(latticeApi, "workflowDefinitions").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        workflows: [
          {
            id: "wf-1",
            name: "First Flow",
            nodes: [
              { id: "n1", type: "trigger", name: "Start", next: "n2", config: {} },
              { id: "n2", type: "output", name: "Finish", next: null, config: {} },
            ],
          },
          { workflow_id: "wf-2", nodes: [] },
        ],
      },
    } as never);
    vi.spyOn(latticeApi, "workflowTriggers").mockResolvedValue({ ok: true, status: 200, source: "live", data: { armed: [] } } as never);
    vi.spyOn(latticeApi, "automationRecipes").mockResolvedValue({ ok: true, status: 200, source: "live", data: { recipes: [] } } as never);
    vi.spyOn(latticeApi, "workflowRuns").mockResolvedValue({ ok: true, status: 200, source: "live", data: { runs: [] } } as never);
    vi.spyOn(latticeApi, "workflowDefinitionRuns").mockResolvedValue({ ok: true, status: 200, source: "live", data: { runs: [{ id: "run-9" }] } } as never);
    const updateSpy = vi.spyOn(latticeApi, "updateWorkflow")
      .mockResolvedValueOnce({ ok: false, status: 409, source: "live", error: "save conflict", data: {} } as never)
      .mockResolvedValue({ ok: true, status: 200, source: "live", data: { ok: true } } as never);

    render(
      <QueryClientProvider client={qc}>
        <WorkflowsPanel />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(screen.getByLabelText("Workflow to edit")).toBeTruthy());

    await userEvent.click(screen.getByRole("button", { name: "Add step" }));
    await waitFor(() => expect(screen.getByTestId("step-inspector-drawer")).toBeTruthy());

    await userEvent.click(screen.getByRole("button", { name: "Apply step" }));
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByTestId("step-inspector-drawer")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Start" }));
    expect(screen.getByTestId("step-inspector-drawer")).toBeTruthy();

    await userEvent.click(screen.getByRole("button", { name: "connect-empty" }));
    await userEvent.click(screen.getByRole("button", { name: "connect-self" }));
    await userEvent.click(screen.getByRole("button", { name: "connect-edge" }));

    await userEvent.click(screen.getByRole("button", { name: "Finish" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove step" }));
    expect(screen.queryByTestId("step-inspector-drawer")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Save graph" }));
    await waitFor(() => expect(updateSpy).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.getByRole("button", { name: "Save graph" })).toBeEnabled());
    await userEvent.click(screen.getByRole("button", { name: "Save graph" }));
    await waitFor(() => expect(updateSpy).toHaveBeenCalledTimes(2));

    await userEvent.selectOptions(screen.getByLabelText("Workflow to edit"), "wf-2");
    await waitFor(() => expect((screen.getByLabelText("Workflow to edit") as HTMLSelectElement).value).toBe("wf-2"));
    vi.unstubAllGlobals();
  });

  it("allows adding a first step when no workflows exist", async () => {
    useAppStore.setState({ mode: "advanced", language: "en" });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.spyOn(latticeApi, "workflowDefinitions").mockResolvedValue({ ok: true, status: 200, source: "live", data: { workflows: [] } } as never);
    vi.spyOn(latticeApi, "workflowTriggers").mockResolvedValue({ ok: true, status: 200, source: "live", data: { armed: [] } } as never);
    vi.spyOn(latticeApi, "automationRecipes").mockResolvedValue({ ok: true, status: 200, source: "live", data: { recipes: [] } } as never);

    render(
      <QueryClientProvider client={qc}>
        <WorkflowsPanel />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(screen.getByRole("button", { name: "Add step" })).toBeTruthy());
    await userEvent.click(screen.getByRole("button", { name: "Add step" }));
    await waitFor(() => expect(screen.getByTestId("step-inspector-drawer")).toBeTruthy());
  });
});
