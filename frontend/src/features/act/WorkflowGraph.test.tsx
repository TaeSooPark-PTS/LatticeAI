import * as React from "react";
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("reactflow", () => ({
  __esModule: true,
  default: ({
    children,
    nodes,
    onNodeClick,
  }: {
    children?: React.ReactNode;
    nodes?: Array<{ id: string; position: { x: number; y: number }; data: Record<string, unknown> }>;
    onNodeClick?: (evt: unknown, node: unknown) => void;
  }) => (
    <div data-testid="reactflow-stub">
      {(nodes || []).map((n) => (
        <button key={n.id} type="button" onClick={() => onNodeClick?.({}, n)}>
          {String(n.data?.label || n.id)}
        </button>
      ))}
      {children}
    </div>
  ),
  Background: () => <div>background</div>,
  Controls: () => <div>controls</div>,
}));

import { WorkflowGraph } from "./WorkflowGraph";

describe("WorkflowGraph", () => {
  it("hosts the canvas behind the act-workflow-graph test id and fires node click", async () => {
    const onNodeClick = vi.fn();
    render(
      <WorkflowGraph
        nodes={[{ id: "a", position: { x: 0, y: 0 }, data: { label: "Node A" } }]}
        edges={[]}
        onNodeClick={onNodeClick}
      />,
    );
    expect(screen.getByTestId("act-workflow-graph")).toBeTruthy();
    expect(screen.getByTestId("reactflow-stub")).toBeTruthy();
    screen.getByRole("button", { name: "Node A" }).click();
    expect(onNodeClick).toHaveBeenCalledTimes(1);
  });
});
