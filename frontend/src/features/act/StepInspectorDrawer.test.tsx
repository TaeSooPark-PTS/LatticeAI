import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Node } from "reactflow";
import { StepInspectorDrawer } from "./StepInspectorDrawer";
import type { DagNodeData } from "./dagLayout";

const NODE: Node<DagNodeData> = {
  id: "step-1",
  position: { x: 0, y: 0 },
  data: {
    label: "Fetch docs",
    nodeType: "tool",
    status: "idle",
    next: "step-2",
    config: { query: "rust" },
  },
};

describe("StepInspectorDrawer", () => {
  it("validates config JSON and applies/removes/closes step edits", async () => {
    const onApply = vi.fn();
    const onRemove = vi.fn();
    const onClose = vi.fn();
    const { rerender } = render(
      <StepInspectorDrawer
        node={NODE}
        allNodeIds={["step-1", "step-2"]}
        language="en"
        onApply={onApply}
        onRemove={onRemove}
        onClose={onClose}
      />,
    );

    const cfg = screen.getByLabelText("Config (JSON)");
    fireEvent.change(cfg, { target: { value: "[1,2]" } });
    await userEvent.click(screen.getByRole("button", { name: "Apply step" }));
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.change(cfg, { target: { value: "{bad" } });
    await userEvent.click(screen.getByRole("button", { name: "Apply step" }));
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.change(screen.getByLabelText("Step name"), { target: { value: "Search HNSW" } });
    await userEvent.selectOptions(screen.getByLabelText("Step type"), "agent");
    await userEvent.selectOptions(screen.getByLabelText("Next step"), "");
    fireEvent.change(cfg, { target: { value: '{"k":5}' } });
    await userEvent.click(screen.getByRole("button", { name: "Apply step" }));
    expect(onApply).toHaveBeenCalledWith("step-1", {
      label: "Search HNSW",
      nodeType: "agent",
      next: null,
      config: { k: 5 },
    });

    fireEvent.change(screen.getByLabelText("Step name"), { target: { value: "   " } });
    await userEvent.click(screen.getByRole("button", { name: "Apply step" }));
    expect(onApply).toHaveBeenCalledWith("step-1", {
      label: "step-1",
      nodeType: "agent",
      next: null,
      config: { k: 5 },
    });

    await userEvent.click(screen.getByRole("button", { name: "Remove step" }));
    expect(onRemove).toHaveBeenCalledWith("step-1");
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();

    rerender(
      <StepInspectorDrawer
        node={{ ...NODE, data: { ...NODE.data, status: "failed", next: null } }}
        allNodeIds={["step-1"]}
        language="ko"
        onApply={onApply}
        onRemove={onRemove}
        onClose={onClose}
      />,
    );
    expect(screen.getByText("단계 편집기")).toBeTruthy();
  });
});
