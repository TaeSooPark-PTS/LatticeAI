import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import * as base from "@/api/base";
import type { SpatialGraph } from "@/api/spatial";
import { ok, renderPage } from "@/test/renderPage";
import { useAppStore } from "@/store/appStore";
import { DigitalBrainExplorer } from "@/pages/brain/DigitalBrainExplorer";
import type GraphManipulator from "./GraphManipulator";
import { expandSpatialGraph } from "./ConnectedManipulator";

type Shown = React.ComponentProps<typeof GraphManipulator>;
const seen = vi.hoisted(() => ({ props: null as unknown }));
vi.mock("./GraphManipulator", () => ({
  default: (props: Shown) => {
    seen.props = props;
    return <div data-testid="arranger">{props.nodes.length}</div>;
  },
}));
vi.mock("@/pages/brain/CytoscapeGraph", () => ({ CytoscapeGraph: () => null }));

const graph = (ids: string[], truncated: boolean): SpatialGraph => ({
  snapshot_id: "s", truncated, ids,
  labels: ids.map((id) => `Label ${id}`), types: ["Concept"], node_types: ids.map(() => 0),
  updated_at: ids.map(() => "2026-01-01T00:00:00Z"), communities: ids.map(() => 3), importance: ids.map(() => 0.5),
  superseded: [1], positions: ids.flatMap((_, index) => [index, 2, 3]), links: [0, 1], community_hulls: [],
});
const props = () => seen.props as Shown;
const count = () => screen.getByTestId("arranger").textContent;

function open() {
  useAppStore.setState({ graphViewMode: "3d", showSuperseded: true });
  renderPage(<DigitalBrainExplorer data={{ nodes: [{ id: "near", title: "Near", type: "Concept" }], edges: [] }} />, { language: "en" });
  fireEvent.click(screen.getByRole("button", { name: "Arrange by hand" }));
}

afterEach(() => {
  vi.restoreAllMocks();
  useAppStore.setState({ graphViewMode: "2d", workspaceId: null });
});

it("turns columns into nodes and links", () => {
  const { nodes, edges } = expandSpatialGraph(graph(["a", "b"], false));
  expect(nodes[1]).toMatchObject({
    id: "b", label: "Label b", type: "Concept", superseded: true, updatedAt: "2026-01-01T00:00:00Z",
    raw: { community_index: 3, position3d: { x: 1, y: 2, z: 3 } },
  });
  expect(nodes[0]!.superseded).toBe(false);
  expect(edges).toEqual([{ source: "a", target: "b" }]);
});

it("loads the whole graph, more of it when asked, and describes a far node", async () => {
  const get = vi.spyOn(base, "get").mockImplementation((async (path: string, shape: unknown, query?: { limit: number }) => (
    path === "/knowledge-graph/spatial"
      ? ok(query!.limit === 25_000 ? graph(["a", "b"], true) : graph(["a", "b", "c"], false))
      : ok(shape)
  )) as never);
  const asked = () => get.mock.calls.filter(([path]) => path === "/knowledge-graph/spatial").map(([, , query]) => query);
  open();
  await waitFor(() => expect(count()).toBe("2"));
  act(() => props().onSelect("b"));
  expect(screen.getByTestId("graph-inspector-drawer").textContent).toMatch("Label b");
  act(() => props().onSelect(null));
  act(() => props().onSelect("unknown"));
  expect(screen.getByTestId("graph-inspector-drawer").textContent).not.toMatch("Label b");
  act(() => props().onBudget!(10_000));
  act(() => props().onBudget!(50_000));
  expect(count()).toBe("2");
  await waitFor(() => expect(count()).toBe("3"));
  act(() => props().onBudget!(100_000));
  expect(asked()).toEqual([{ limit: 25_000 }, { limit: 50_000 }]);
  act(() => useAppStore.setState({ workspaceId: "other" }));
  expect(screen.queryByTestId("arranger")).toBeNull();
  await waitFor(() => expect(count()).toBe("3"));
});

it("keeps the nodes on screen when the whole graph cannot be loaded", async () => {
  vi.spyOn(base, "get").mockImplementation((async (_: string, shape: unknown) => (
    { ok: false, status: 500, data: shape, source: "unavailable", error: "broken" }
  )) as never);
  open();
  await waitFor(() => expect(count()).toBe("1"));
  expect(screen.getByRole("alert").textContent).toMatch("could not be loaded");
});
