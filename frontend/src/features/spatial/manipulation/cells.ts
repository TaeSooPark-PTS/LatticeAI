export const CELL_NODES = 96;
const MAX_SIDE = 40;

export type CellGrid = {
  order: Uint32Array;
  home: Uint32Array;
  count: number;
  cells: number;
  start: Uint32Array;
  center: Float32Array;
  radius: Float32Array;
  largest: Float32Array;
};

export type Lens = {
  planes: ArrayLike<number>;
  eye: readonly [number, number, number];
  pixels: number;
};

export type Levels = { full: Uint32Array; simple: Uint32Array; dots: Uint32Array };
export type LevelCounts = { full: number; simple: number; dots: number; visible: number; inView: number };

export const FULL_LIMIT = 1200;
export const SIMPLE_LIMIT = 12_000;
const FULL_PIXELS = 9;
const SIMPLE_PIXELS = 3;

export function buildCells(position: Float32Array, size: Float32Array, shown: Uint8Array): CellGrid {
  const low = [Infinity, Infinity, Infinity];
  const high = [-Infinity, -Infinity, -Infinity];
  const members: number[] = [];
  for (let index = 0; index < shown.length; index += 1) {
    if (!shown[index]) continue;
    members.push(index);
    for (let axis = 0; axis < 3; axis += 1) {
      const value = position[index * 3 + axis]!;
      if (value < low[axis]!) low[axis] = value;
      if (value > high[axis]!) high[axis] = value;
    }
  }
  const count = members.length;
  const side = Math.max(1, Math.min(MAX_SIDE, Math.ceil(Math.cbrt(count / CELL_NODES))));
  const step = low.map((value, axis) => Math.max(1e-6, (high[axis]! - value) / side));
  const slots = side ** 3;
  const slot = new Uint32Array(count);
  const fill = new Uint32Array(slots + 1);
  members.forEach((index, at) => {
    let key = 0;
    for (let axis = 0; axis < 3; axis += 1) {
      key = key * side + Math.min(side - 1, Math.floor((position[index * 3 + axis]! - low[axis]!) / step[axis]!));
    }
    slot[at] = key;
    fill[key + 1]! += 1;
  });
  for (let key = 0; key < slots; key += 1) fill[key + 1]! += fill[key]!;
  const occupied: number[] = [];
  for (let key = 0; key < slots; key += 1) if (fill[key + 1]! > fill[key]!) occupied.push(key);
  const start = new Uint32Array(occupied.length + 1);
  occupied.forEach((key, cell) => { start[cell] = fill[key]!; });
  start[occupied.length] = count;
  const order = new Uint32Array(count);
  members.forEach((index, at) => {
    const key = slot[at]!;
    order[fill[key]!] = index;
    fill[key]! += 1;
  });
  const grid: CellGrid = {
    order,
    home: new Uint32Array(shown.length),
    count,
    cells: occupied.length,
    start,
    center: new Float32Array(occupied.length * 3),
    radius: new Float32Array(occupied.length),
    largest: new Float32Array(occupied.length),
  };
  for (let cell = 0; cell < grid.cells; cell += 1) enclose(grid, cell, position, size);
  return grid;
}

function enclose(grid: CellGrid, cell: number, position: Float32Array, size: Float32Array) {
  const from = grid.start[cell]!;
  const to = grid.start[cell + 1]!;
  const middle = [0, 0, 0];
  for (let axis = 0; axis < 3; axis += 1) {
    let low = Infinity;
    let high = -Infinity;
    for (let at = from; at < to; at += 1) {
      const value = position[grid.order[at]! * 3 + axis]!;
      if (value < low) low = value;
      if (value > high) high = value;
    }
    middle[axis] = (low + high) / 2;
  }
  let radius = 0;
  let largest = 0;
  for (let at = from; at < to; at += 1) {
    const index = grid.order[at]!;
    const reach = Math.hypot(
      position[index * 3]! - middle[0]!,
      position[index * 3 + 1]! - middle[1]!,
      position[index * 3 + 2]! - middle[2]!,
    ) + size[index]!;
    grid.home[index] = cell;
    if (reach > radius) radius = reach;
    if (size[index]! > largest) largest = size[index]!;
  }
  grid.center.set(middle, cell * 3);
  grid.radius[cell] = radius;
  grid.largest[cell] = largest;
}

export function stretchCell(grid: CellGrid, index: number, position: Float32Array, size: Float32Array) {
  const cell = grid.home[index]!;
  const reach = Math.hypot(
    position[index * 3]! - grid.center[cell * 3]!,
    position[index * 3 + 1]! - grid.center[cell * 3 + 1]!,
    position[index * 3 + 2]! - grid.center[cell * 3 + 2]!,
  ) + size[index]!;
  grid.radius[cell] = Math.max(grid.radius[cell]!, reach);
}

function inside(grid: CellGrid, cell: number, planes: ArrayLike<number>) {
  for (let plane = 0; plane < 24; plane += 4) {
    const distance = planes[plane]! * grid.center[cell * 3]!
      + planes[plane + 1]! * grid.center[cell * 3 + 1]!
      + planes[plane + 2]! * grid.center[cell * 3 + 2]!
      + planes[plane + 3]!;
    if (distance < -grid.radius[cell]!) return false;
  }
  return true;
}

export function chooseVisible(grid: CellGrid, lens: Lens, budget: number, out: Levels): LevelCounts {
  const counts = { full: 0, simple: 0, dots: 0, visible: 0, inView: 0 };
  const seen: Array<{ cell: number; distance: number }> = [];
  for (let cell = 0; cell < grid.cells; cell += 1) {
    if (!inside(grid, cell, lens.planes)) continue;
    counts.inView += grid.start[cell + 1]! - grid.start[cell]!;
    const distance = Math.hypot(
      grid.center[cell * 3]! - lens.eye[0],
      grid.center[cell * 3 + 1]! - lens.eye[1],
      grid.center[cell * 3 + 2]! - lens.eye[2],
    ) - grid.radius[cell]!;
    seen.push({ cell, distance });
  }
  seen.sort((a, b) => a.distance - b.distance);
  // WHY: beyond the budget every cell keeps the same share, so distant clusters thin out instead of vanishing.
  const share = Math.min(1, budget / Math.max(1, counts.inView));
  let owed = 0;
  for (const { cell, distance } of seen) {
    const pixels = grid.largest[cell]! * lens.pixels / Math.max(0.05, distance);
    const from = grid.start[cell]!;
    const total = grid.start[cell + 1]! - from;
    owed += total * share;
    const take = Math.min(total, Math.floor(owed + 1e-6) - counts.visible, budget - counts.visible);
    counts.visible += take;
    for (let at = from; at < from + take; at += 1) {
      const index = grid.order[at]!;
      if (pixels >= FULL_PIXELS && counts.full < FULL_LIMIT) out.full[counts.full++] = index;
      else if (pixels >= SIMPLE_PIXELS && counts.simple < SIMPLE_LIMIT) out.simple[counts.simple++] = index;
      else out.dots[counts.dots++] = index;
    }
  }
  return counts;
}
