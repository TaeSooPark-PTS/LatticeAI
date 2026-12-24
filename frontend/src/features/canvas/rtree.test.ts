import { expect, it } from "vitest";
import { intersects, RTree, type Box } from "./rtree";

type Item = Box & { id: number };

function random(seed: number) {
  let state = seed;
  return () => {
    state = Math.imul(state ^ (state >>> 15), 0x2c1b3c6d) + 0x9e3779b9 | 0;
    return ((state ^ (state >>> 12)) >>> 0) / 2 ** 32;
  };
}

const next = random(7);
const item = (id: number): Item => {
  const x = next() * 10_000;
  const y = next() * 10_000;
  return { id, minX: x, minY: y, maxX: x + next() * 300, maxY: y + next() * 300 };
};
const ids = (items: Item[]) => items.map((entry) => entry.id).sort((a, b) => a - b);

function check(tree: RTree<Item>, items: Set<Item>) {
  for (let i = 0; i < 40; i += 1) {
    const size = i % 4 === 0 ? 12_000 : next() * 2500;
    const x = next() * 10_000 - 500;
    const y = next() * 10_000 - 500;
    const area = { minX: x, minY: y, maxX: x + size, maxY: y + size };
    expect(ids(tree.search(area))).toEqual(ids([...items].filter((entry) => intersects(entry, area))));
  }
}

it("finds exactly what a full scan finds after loads, inserts and removals", () => {
  const tree = new RTree<Item>();
  const items = new Set(Array.from({ length: 3000 }, (_, id) => item(id)));
  tree.load([...items]);
  check(tree, items);
  for (let id = 3000; id < 5000; id += 1) {
    const entry = item(id);
    items.add(entry);
    tree.insert(entry);
  }
  check(tree, items);
  for (const entry of [...items]) {
    if (next() < 0.8) {
      items.delete(entry);
      expect(tree.remove(entry)).toBe(true);
    }
  }
  check(tree, items);
  for (const entry of items) tree.remove(entry);
  expect(tree.bounds()).toBeNull();
  expect(tree.search({ minX: -1e9, minY: -1e9, maxX: 1e9, maxY: 1e9 })).toEqual([]);
});

it("handles an empty load, stacked items and items it does not hold", () => {
  const tree = new RTree<Item>();
  tree.load([]);
  expect(tree.bounds()).toBeNull();
  const stacked = Array.from({ length: 60 }, (_, id) => ({ id, minX: 0, minY: 0, maxX: 10, maxY: 10 }));
  stacked.forEach((entry) => tree.insert(entry));
  expect(tree.search({ minX: 5, minY: 5, maxX: 5, maxY: 5 })).toHaveLength(60);
  expect(tree.remove({ ...stacked[0]! })).toBe(false);
  expect(tree.remove({ ...stacked[0]!, maxX: 99 })).toBe(false);
  expect(tree.bounds()).toMatchObject({ minX: 0, maxX: 10 });
});
