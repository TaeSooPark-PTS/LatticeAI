import { act, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode } from "react";
import * as THREE from "three";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ok, renderPage } from "@/test/renderPage";
import { useAppStore } from "@/store/appStore";
import { gpu, resetGpu } from "@/test/threeHarness";
import { DigitalBrainExplorer } from "@/pages/brain/DigitalBrainExplorer";
import GraphManipulator from "./GraphManipulator";

const support = vi.hoisted(() => ({ webgl: true }));
vi.mock("three", async (original) => (await import("@/test/threeHarness")).mockThree(await original()));
vi.mock("@/features/brain3d/webglSupport", () => ({ detectWebGLSupport: () => support.webgl, prefersReducedMotion: () => true }));
vi.mock("@/features/brain3d/Brain3DCanvas", () => ({ Brain3DCanvas: () => <div data-testid="orbit-view" /> }));
vi.mock("@/pages/brain/CytoscapeGraph", () => ({ CytoscapeGraph: () => null }));

let frames: Map<number, FrameRequestCallback>;
let now = 0;
let clock = 0;
let width = 800;
let observers: Array<() => void>;

const node = (id: string, x: number, community: string | number | undefined, updatedAt?: string, y = 0) => ({
  id,
  label: `Node ${id}`,
  type: x < 5 ? "concept" : "document",
  importance: 0.5,
  updatedAt,
  raw: { community_id: community, position3d: { x, y, z: 0 } },
});
const nodes = [
  node("a", -2, "one", "2026-01-01"),
  node("b", 0, "one", "2026-02-01"),
  node("c", 2, 7, "2026-03-01"),
  node("d", 0, undefined, undefined, 1.5),
];
const edges = [{ source: "a", target: "b" }, { source: "b", target: "c" }];
const onSelect = vi.fn();

const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const status = () => screen.getByRole("status").textContent;
const host = () => screen.getByRole("application", { name: "Arrange the 3D knowledge graph" });
const canvas = () => host().querySelector("canvas")!;
const step = (ms = 20) => act(() => {
  now += ms;
  clock += 1000;
  const due = [...frames.values()];
  frames.clear();
  due.forEach((callback) => callback(now));
});
const positions = () => {
  const points = gpu.lastScene!.getObjectByProperty("type", "Points") as THREE.Points;
  return points.geometry.getAttribute("position");
};
const xOf = (index: number) => positions().getX(index);
const at = (index: number): [number, number] => {
  const point = new THREE.Vector3().fromBufferAttribute(positions() as THREE.BufferAttribute, index).project(gpu.lastCamera!);
  return [(point.x + 1) * 400, (1 - point.y) * 300];
};

function pointer(type: string, [x, y]: [number, number], more: object = {}) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, ...more });
  Object.defineProperty(event, "pointerId", { value: (more as { pointerId?: number }).pointerId ?? 1 });
  fireEvent(canvas(), event);
}
const pick = (index: number, more: object = {}) => {
  const place = at(index);
  pointer("pointerdown", place, more);
  pointer("pointerup", place, more);
  step();
};
function open(props: Partial<React.ComponentProps<typeof GraphManipulator>> = {}, list = nodes) {
  const view = render(
    <StrictMode>
      <GraphManipulator nodes={list} edges={edges} spatialData={{}} showSuperseded onSelect={onSelect} language="en" {...props} />
    </StrictMode>,
  );
  step();
  return view;
}

beforeEach(() => {
  resetGpu();
  support.webgl = true;
  frames = new Map();
  observers = [];
  width = 800;
  let id = 0;
  onSelect.mockReset();
  useAppStore.setState({ language: "en", theme: "dark" });
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
    frames.set(++id, callback);
    return id;
  });
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation((key) => { frames.delete(key); });
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(() => width);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(() => 600);
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 800, 600));
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { observers.push(callback); }
    observe() {}
    disconnect() {}
  });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("draws every node, then asks for no frame until something changes", () => {
  open();
  expect(status()).toBe("Drawing 4 of 4 in view, 4 in all. 2 of 2 connections, 0 groups.");
  expect(frames.size).toBe(0);
  fireEvent.wheel(canvas(), { deltaY: -400 });
  expect(frames.size).toBe(1);
  step();
  width = 0;
  act(() => observers.at(-1)!());
  step();
  expect(gpu.renderers.at(-1)!.size).toEqual([1, 600]);
  expect(frames.size).toBe(0);
});

it("picks nodes, groups them, opens the group and resets", () => {
  open();
  expect(button("Group 0 picked")).toBeDisabled();
  pick(0);
  expect(onSelect).toHaveBeenLastCalledWith("a");
  pick(2, { shiftKey: true });
  expect(onSelect).toHaveBeenLastCalledWith(null);
  click("Group 2 picked");
  step();
  expect(status()).toMatch("Drawing 3 of 3 in view, 4 in all. 2 of 2 connections, 1 groups.");
  expect(host().textContent).toMatch("Node a · group of 2");
  click("Ungroup");
  step();
  expect(status()).toMatch("0 groups");
  click("Fold every cluster");
  step();
  expect(status()).toMatch("1 groups");
  click("Reset the layout");
  click("Show all");
  step();
  expect(status()).toMatch("Drawing 4 of 4");
  pick(0);
  fireEvent.keyDown(host(), { key: "Escape" });
  expect(onSelect).toHaveBeenLastCalledWith(null);
  expect(button("Group 0 picked")).toBeDisabled();
});

it("drags a node under the pointer, and rotates when dragging empty space", () => {
  open();
  const [x, y] = at(2);
  const before = xOf(2);
  pointer("pointerdown", [x, y]);
  pointer("pointerdown", [5, 5], { pointerId: 2 });
  pointer("pointermove", [x + 1, y]);
  expect(xOf(2)).toBe(before);
  pointer("pointermove", [x + 60, y - 30]);
  pointer("pointermove", [0, 0], { pointerId: 2 });
  step();
  const landed = at(2);
  expect(landed[0]).toBeCloseTo(x + 60, 0);
  expect(landed[1]).toBeCloseTo(y - 30, 0);
  pointer("pointerup", [0, 0], { pointerId: 2 });
  pointer("pointerup", [x + 60, y - 30]);
  step();
  expect(at(2)[0]).toBeCloseTo(x + 60, 0);
  const eye = gpu.lastCamera!.position.clone();
  pointer("pointerdown", [5, 5], { button: 2 });
  pointer("pointerdown", [5, 5]);
  pointer("pointermove", [105, 5]);
  pointer("pointercancel", [105, 5]);
  step();
  expect(gpu.lastCamera!.position.distanceTo(eye)).toBeGreaterThan(0.5);
  pointer("pointerdown", [5, 5]);
  pointer("pointerup", [5, 5]);
  expect(onSelect).toHaveBeenLastCalledWith(null);
});

it("names the node under the pointer", () => {
  open();
  pointer("pointermove", at(1));
  const tooltip = [...host().querySelectorAll<HTMLElement>("*")].find((item) => item.textContent === "Node b" && item.getAttribute("role") === "tooltip")
    ?? host().querySelector<HTMLElement>(".brain-3d-tooltip")!;
  expect(tooltip.textContent).toBe("Node b");
  pointer("pointermove", [2, 2]);
  expect(tooltip.hidden).toBe(true);
});

it("moves the view with the keyboard", () => {
  open();
  const eye = () => gpu.lastCamera!.position.clone();
  let last = eye();
  for (const key of ["ArrowRight", "ArrowLeft", "ArrowUp", "ArrowDown", "+", "=", "-"]) {
    fireEvent.keyDown(host(), { key });
    step();
    expect(eye().distanceTo(last)).toBeGreaterThan(0.05);
    last = eye();
  }
  fireEvent.keyDown(host(), { key: "x" });
  expect(frames.size).toBe(0);
});

it("slices time and says how many undated nodes that hides", () => {
  open();
  const [since, until] = screen.getAllByRole("slider").slice(1);
  expect(screen.queryByText(/without a date/)).toBeNull();
  fireEvent.change(until!, { target: { value: "600" } });
  step();
  expect(screen.getByText("1 without a date are hidden")).toBeTruthy();
  expect(status()).toMatch("Drawing 2 of 2");
  fireEvent.change(since!, { target: { value: "800" } });
  step();
  expect(status()).toMatch("Drawing 0 of 0");
  click("Show all");
  fireEvent.change(until!, { target: { value: "1000" } });
  fireEvent.change(since!, { target: { value: "0" } });
  step();
  expect(status()).toMatch("Drawing 4 of 4");
});

it("separates clusters, takes one apart and clusters by kind", () => {
  open();
  const gap = () => xOf(2) - xOf(0);
  const start = gap();
  fireEvent.change(screen.getAllByRole("slider")[0]!, { target: { value: "1" } });
  step();
  expect(gap()).toBeGreaterThan(start);
  pick(0);
  click("Take the cluster apart");
  step();
  expect(button("Take the cluster apart")).toHaveAttribute("aria-pressed", "true");
  fireEvent.change(screen.getByRole("combobox", { name: "Cluster by" }), { target: { value: "type" } });
  step();
  click("Fold every cluster");
  step();
  expect(status()).toMatch("Drawing 1 of 1");
});

it("keeps to the node and frame budgets", () => {
  const many = Array.from({ length: 12_000 }, (_, index) => ({
    ...node(`n${index}`, (index % 100) / 25 - 2, index % 5, undefined, Math.floor(index / 100) / 30 - 2),
    importance: index === 11_000 ? 1 : 0.5,
  }));
  open({}, many);
  fireEvent.change(screen.getByRole("combobox", { name: "Most nodes to draw" }), { target: { value: "10000" } });
  step();
  expect(status()).toMatch("Drawing 10,000 of 12,000 in view");
  expect(host().textContent).toMatch("Node n11000");
  fireEvent.click(screen.getByRole("checkbox", { name: "Rotate slowly" }));
  const renderer = gpu.renderers.at(-1)!;
  for (const fps of [15, 30, 60]) {
    fireEvent.change(screen.getByRole("combobox", { name: "Redraw" }), { target: { value: String(fps) } });
    step(100);
    const before = renderer.renders;
    for (let i = 0; i < 120; i += 1) step(1000 / 120);
    expect(Math.abs(renderer.renders - before - fps)).toBeLessThanOrEqual(1);
  }
  fireEvent.change(screen.getByRole("combobox", { name: "Redraw" }), { target: { value: "0" } });
  step();
  expect(frames.size).toBe(0);
  expect(screen.getByRole("checkbox", { name: "Rotate slowly" })).toBeDisabled();
});

it("limits how often the counts repaint", () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  open();
  fireEvent.click(screen.getByRole("checkbox", { name: "Rotate slowly" }));
  act(() => {
    for (let i = 0; i < 3; i += 1) {
      now += 20;
      const due = [...frames.values()];
      frames.clear();
      due.forEach((callback) => callback(now));
    }
  });
  act(() => { vi.runAllTimers(); });
  expect(status()).toMatch("Drawing 4 of 4");
  vi.useRealTimers();
});

it("skips superseded nodes on request and handles a graph without dates", () => {
  const old = { ...node("old", 1, "one"), raw: { community_id: "one", superseded: true, status: "superseded", position3d: { x: 1, y: 1, z: 0 } } };
  open({ showSuperseded: false }, [node("a", 0, "one"), old] as never);
  expect(status()).toMatch("1 in all");
  expect(screen.getAllByRole("slider")).toHaveLength(1);
});

it("releases the GPU when closed and explains when 3D is lost or missing", () => {
  const first = open();
  const renderer = gpu.renderers.at(-1)!;
  first.unmount();
  expect([renderer.disposed, renderer.contextLost, frames.size]).toEqual([true, true, 0]);
  const second = open();
  fireEvent(canvas(), new Event("webglcontextlost", { cancelable: true }));
  expect(status()).toBe("Arranging in 3D is not available on this device.");
  second.unmount();
  gpu.failRenderer = true;
  const third = render(<GraphManipulator nodes={nodes} edges={edges} spatialData={{}} showSuperseded onSelect={onSelect} language="en" />);
  expect(status()).toMatch("not available");
  third.unmount();
  gpu.failRenderer = false;
  support.webgl = false;
  render(<GraphManipulator nodes={nodes} edges={edges} spatialData={{}} showSuperseded onSelect={onSelect} language="en" />);
  expect(status()).toMatch("not available");
});

it("opens from the 3D explorer and returns to the orbit view", async () => {
  useAppStore.setState({ graphViewMode: "3d" });
  renderPage(<DigitalBrainExplorer data={{ nodes: [{ id: "a", title: "A" }, { id: "b", title: "B" }], edges: [] }} />, { language: "en", api: { graph: ok({}) } });
  await screen.findByTestId("orbit-view");
  click("Arrange by hand");
  await screen.findByTestId("graph-manipulator");
  expect(screen.queryByTestId("orbit-view")).toBeNull();
  click("Arrange by hand");
  await screen.findByTestId("orbit-view");
});
