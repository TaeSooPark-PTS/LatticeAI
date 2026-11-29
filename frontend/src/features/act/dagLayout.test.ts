import { describe, expect, it } from "vitest";
import { computeDagLayout, serializeDagNodes } from "./dagLayout";

describe("dagLayout", () => {
  it("computes Sugiyama layers for branched DAGs and guards against cycles", () => {
    const layout = computeDagLayout(
      [
        { id: "trigger", type: "trigger", name: "Start", next: "branch", branches: ["a", "b"] },
        { id: "a", type: "tool", next: "end" },
        { id: "b", type: "agent", next: "end", status: "running" },
        { id: "end", type: "output", next: "end" },
        { id: "cycle1", type: "tool", next: "cycle2" },
        { id: "cycle2", type: "tool", next: "cycle1" },
        { id: "trigger", type: "tool" },
      ],
      { b: "running" },
    );

    expect(layout.layers.length).toBeGreaterThanOrEqual(3);
    const nodeB = layout.nodes.find((n) => n.id === "b")!;
    expect(nodeB.data.status).toBe("running");
    expect(layout.edges.find((e) => e.source === "b")?.animated).toBe(true);
    expect(layout.nodes.find((n) => n.id === "cycle1")).toBeTruthy();

    const serialized = serializeDagNodes(layout.nodes, layout.edges);
    const trig = serialized.find((s) => s.id === "trigger")!;
    expect(trig.branches).toEqual(["a", "b"]);
  });

  it("handles blank ids, duplicate branches, diamond rank bumps, and status labels", () => {
    const layout = computeDagLayout([
      { id: "", branches: ["x", "x", " "], config: { k: 1 } },
      { id: "x", next: "y", status: "done" },
      { id: "y", next: "z" },
      { id: "z" },
      { id: "step-1", next: "z" },
    ]);
    expect(layout.nodes[0]?.id).toBe("step-1");
    expect(layout.nodes[0]?.data.nodeType).toBe("tool");
    expect(layout.nodes[1]?.data.status).toBe("done");
    const serialized = serializeDagNodes(layout.nodes, [
      { id: "d1", source: "x", target: "y" },
      { id: "d2", source: "x", target: "y" },
    ]);
    expect(serialized[0]?.next).toBeNull();
  });
});
