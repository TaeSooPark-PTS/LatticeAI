import { expect, it } from "vitest";
import { Frustum, Matrix4, PerspectiveCamera } from "three";
import { buildCells, chooseVisible, FULL_LIMIT, SIMPLE_LIMIT, stretchCell, type Levels } from "./cells";

function cloud(count: number, reach = 10) {
  let state = 11;
  const next = () => (state = (state * 16807) % 2147483647) / 2147483647;
  return {
    position: Float32Array.from({ length: count * 3 }, () => (next() - 0.5) * reach),
    size: Float32Array.from({ length: count }, () => 0.02 + next() * 0.05),
    shown: Uint8Array.from({ length: count }, () => Number(next() > 0.1)),
  };
}
const levels = (count: number): Levels => ({
  full: new Uint32Array(FULL_LIMIT),
  simple: new Uint32Array(SIMPLE_LIMIT),
  dots: new Uint32Array(count),
});
function lens(z: number, pixels = 700) {
  const camera = new PerspectiveCamera(44, 1.6, 0.05, 200);
  camera.position.set(0, 0, z);
  camera.updateMatrixWorld();
  const frustum = new Frustum().setFromProjectionMatrix(new Matrix4().multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse));
  return {
    frustum,
    view: {
      planes: frustum.planes.flatMap(({ normal, constant }) => [normal.x, normal.y, normal.z, constant]),
      eye: [0, 0, z] as const,
      pixels,
    },
  };
}
const drawn = (out: Levels, counts: { full: number; simple: number; dots: number }) => [
  ...out.full.subarray(0, counts.full),
  ...out.simple.subarray(0, counts.simple),
  ...out.dots.subarray(0, counts.dots),
];

it("puts every shown node in exactly one cell that encloses it", () => {
  const { position, size, shown } = cloud(5000);
  const grid = buildCells(position, size, shown);
  const members = [...shown.keys()].filter((index) => shown[index]);
  expect([...grid.order].sort((a, b) => a - b)).toEqual(members);
  expect(grid.cells).toBeGreaterThan(20);
  for (let cell = 0; cell < grid.cells; cell += 1) {
    for (let at = grid.start[cell]!; at < grid.start[cell + 1]!; at += 1) {
      const index = grid.order[at]!;
      const away = Math.hypot(...[0, 1, 2].map((axis) => position[index * 3 + axis]! - grid.center[cell * 3 + axis]!));
      expect(away + size[index]!).toBeLessThanOrEqual(grid.radius[cell]! + 1e-5);
      expect(grid.home[index]).toBe(cell);
    }
  }
});

it.each([12, 3, 0])("draws every node inside the view and skips cells outside it from %f away", (z) => {
  const { position, size, shown } = cloud(8000);
  const out = levels(8000);
  const { frustum, view } = lens(z);
  const counts = chooseVisible(buildCells(position, size, shown), view, 100_000, out);
  const chosen = new Set(drawn(out, counts));
  expect(chosen.size).toBe(counts.visible);
  expect(counts.visible).toBe(counts.inView);
  const inside = [...shown.keys()].filter((index) => shown[index]
    && frustum.planes.every(({ normal, constant }) =>
      normal.x * position[index * 3]! + normal.y * position[index * 3 + 1]! + normal.z * position[index * 3 + 2]! + constant >= 0));
  expect(inside.filter((index) => !chosen.has(index))).toEqual([]);
  if (z < 12) expect(counts.visible).toBeLessThan(7000);
});

it("spends the node budget exactly and shares it between near and far", () => {
  const { position, size, shown } = cloud(20_000);
  const grid = buildCells(position, size, shown);
  const out = levels(20_000);
  const { view } = lens(16);
  const counts = chooseVisible(grid, view, 5000, out);
  expect(counts.inView).toBe(grid.count);
  expect(counts.visible).toBe(5000);
  const chosen = drawn(out, counts);
  const near = chosen.filter((index) => position[index * 3 + 2]! > 0).length;
  expect(near / 5000).toBeGreaterThan(0.45);
  expect(near / 5000).toBeLessThan(0.55);
});

it("lowers the shape as nodes get smaller on screen and never overfills a level", () => {
  const { position, size, shown } = cloud(20_000);
  const grid = buildCells(position, size, shown);
  const out = levels(20_000);
  const far = chooseVisible(grid, lens(150).view, 100_000, out);
  expect([far.full, far.simple, far.dots]).toEqual([0, 0, grid.count]);
  const middle = chooseVisible(grid, lens(14).view, 100_000, out);
  expect(middle.full).toBe(0);
  expect(middle.simple).toBeGreaterThan(0);
  const close = chooseVisible(grid, lens(14, 1e6).view, 100_000, out);
  expect([close.full, close.simple]).toEqual([FULL_LIMIT, SIMPLE_LIMIT]);
  expect(close.full + close.simple + close.dots).toBe(close.visible);
});

it("keeps a moved node visible before the cells are rebuilt", () => {
  const position = Float32Array.from([0, 0, 0, 500, 0, 0]);
  const size = Float32Array.from([0.1, 0.1]);
  const grid = buildCells(position, size, Uint8Array.from([1, 0]));
  const out = levels(2);
  position[0] = 60;
  const { view } = lens(200);
  stretchCell(grid, 0, position, size);
  expect(grid.radius[0]).toBeCloseTo(60.1);
  expect(chooseVisible(grid, view, 10, out).visible).toBe(1);
  const empty = buildCells(position, size, new Uint8Array(2));
  expect(chooseVisible(empty, view, 10, out)).toEqual({ full: 0, simple: 0, dots: 0, visible: 0, inView: 0 });
});
