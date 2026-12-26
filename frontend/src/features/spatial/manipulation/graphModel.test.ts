import { expect, it } from "vitest";
import type { Brain3DPoint } from "@/features/brain3d/brainGrowth";
import { GraphModel, type ModelNode } from "./graphModel";

const HIGHLIGHT = [1, 0, 1] as const;
const node = (id: string, x: number, cluster: string, time = NaN): ModelNode => ({
  point: { id, label: id, x, y: 0, z: 0, radius: 0.1, colorHex: 0x3366ff, importance: 0.5 } as Brain3DPoint,
  cluster,
  time,
});
const make = () => new GraphModel(
  [node("a", 0, "left", 100), node("b", 2, "left", 200), node("c", 10, "right", 300), node("d", 14, "right"), node("e", 20, "alone", 400)],
  [{ source: "a", target: "b" }, { source: "b", target: "c" }, { source: "a", target: "gone" }, { source: "gone", target: "a" }, { source: "a", target: "a" }],
  HIGHLIGHT,
);
const xs = (model: GraphModel) => Array.from({ length: model.count }, (_, index) => Number(model.position[index * 3]!.toFixed(3)));
const shown = (model: GraphModel) => [...model.shown];

it("reads clusters, links and dates", () => {
  const model = make();
  expect(model.clusters).toEqual(["left", "right", "alone"]);
  expect([...model.links]).toEqual([0, 1, 1, 2]);
  expect([model.timeBounds, model.undated]).toEqual([[100, 400], 1]);
  expect(xs(model)).toEqual([0, 2, 10, 14, 20]);
  expect(model.clusterOf(3)).toBe("right");
  expect(new GraphModel([node("a", 0, "x", 5)], [], HIGHLIGHT).timeBounds).toBeNull();
  expect(new GraphModel([], [], HIGHLIGHT).count).toBe(0);
});

it("slices by time and drops hidden nodes from the selection", () => {
  const model = make();
  model.select([0, 2, 3]);
  model.slice([150, 300]);
  expect(shown(model)).toEqual([0, 1, 1, 0, 0]);
  expect([...model.selected]).toEqual([2]);
  model.slice(null);
  expect(shown(model)).toEqual([1, 1, 1, 1, 1]);
});

it("moves the picked nodes together and keeps the move after a refresh", () => {
  const model = make();
  expect(model.move(4, [1, 2, 3])).toEqual([4]);
  model.select([0, 1]);
  expect(model.move(1, [5, 0, 0])).toEqual([0, 1]);
  const live = xs(model);
  model.refresh();
  expect(xs(model)).toEqual(live);
  expect(live).toEqual([5, 7, 10, 14, 21]);
  model.reset();
  expect(xs(model)).toEqual([0, 2, 10, 14, 20]);
});

it("groups nodes into one that sits at their middle, moves whole and opens again", () => {
  const model = make();
  model.select([0]);
  model.groupSelected();
  expect(model.grouped).toBe(0);
  model.toggle(2);
  model.groupSelected();
  expect(shown(model)).toEqual([1, 1, 0, 1, 1]);
  expect([model.grouped, model.groupSize(0), model.groupSize(1), model.anchor(2)]).toEqual([1, 2, 1, 0]);
  expect(xs(model)[0]).toBe(5);
  model.move(0, [1, 0, 0]);
  const live = xs(model)[0];
  model.refresh();
  expect(xs(model)[0]).toBe(live);
  model.toggle(1);
  model.groupSelected();
  expect([model.grouped, model.groupSize(0)]).toEqual([1, 3]);
  model.slice([250, 500]);
  expect(shown(model)).toEqual([1, 0, 0, 0, 1]);
  expect(xs(model)[0]).toBe(11);
  model.slice([350, 500]);
  expect(shown(model)).toEqual([0, 0, 0, 0, 1]);
  model.slice(null);
  model.select([0, 4]);
  model.ungroup();
  expect([...model.selected].sort()).toEqual([0, 1, 2]);
  expect(xs(model)).toEqual([1, 2, 11, 14, 20]);
});

it("folds every cluster, separates clusters and takes one apart", () => {
  const model = make();
  model.groupClusters();
  expect(shown(model)).toEqual([1, 0, 1, 0, 1]);
  model.select([0]);
  expect(model.isSpread(0)).toBe(false);
  model.spreadSelected();
  expect([model.isSpread(0), model.isSpread(2), model.grouped]).toEqual([true, false, 1]);
  expect(shown(model)).toEqual([1, 1, 1, 0, 1]);
  expect(xs(model).slice(0, 2)).toEqual([-1.4, 3.4]);
  model.spreadSelected();
  expect(xs(model).slice(0, 2)).toEqual([0, 2]);
  model.select([]);
  model.ungroup();
  expect(model.grouped).toBe(0);
  model.separate(1);
  expect(xs(model)).toEqual([1, 3, 22, 26, 40]);
});

it("marks picked nodes by colour and size", () => {
  const model = make();
  const size = model.size[1]!;
  model.toggle(1);
  expect([...model.color.subarray(3, 6)]).toEqual([...HIGHLIGHT]);
  expect(model.size[1]).toBeCloseTo(size * 1.7);
  model.toggle(1);
  expect(model.color[5]).toBe(1);
  expect(model.color[3]).toBeCloseTo(0.2);
});
