export type Box = { minX: number; minY: number; maxX: number; maxY: number };

type Node<T extends Box> = Box & { leaf: true; items: T[] } | Box & { leaf: false; items: Node<T>[] };

const MAX_ENTRIES = 12;
const MIN_ENTRIES = 5;

export function intersects(a: Box, b: Box): boolean {
  return a.minX <= b.maxX && a.maxX >= b.minX && a.minY <= b.maxY && a.maxY >= b.minY;
}

function contains(a: Box, b: Box): boolean {
  return a.minX <= b.minX && a.minY <= b.minY && a.maxX >= b.maxX && a.maxY >= b.maxY;
}

function bounds(items: readonly Box[]): Box {
  const box = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity };
  for (const item of items) grow(box, item);
  return box;
}

function grow(box: Box, item: Box) {
  box.minX = Math.min(box.minX, item.minX);
  box.minY = Math.min(box.minY, item.minY);
  box.maxX = Math.max(box.maxX, item.maxX);
  box.maxY = Math.max(box.maxY, item.maxY);
}

function area(box: Box): number {
  return (box.maxX - box.minX) * (box.maxY - box.minY);
}

function enlargement(box: Box, item: Box): number {
  const width = Math.max(box.maxX, item.maxX) - Math.min(box.minX, item.minX);
  const height = Math.max(box.maxY, item.maxY) - Math.min(box.minY, item.minY);
  return width * height - area(box);
}

const byX = (a: Box, b: Box) => a.minX + a.maxX - b.minX - b.maxX;
const byY = (a: Box, b: Box) => a.minY + a.maxY - b.minY - b.maxY;

function tiles<I extends Box>(items: I[]): I[][] {
  const strips = Math.ceil(Math.sqrt(Math.ceil(items.length / MAX_ENTRIES)));
  const perStrip = Math.ceil(items.length / strips);
  const groups: I[][] = [];
  const sorted = [...items].sort(byX);
  for (let start = 0; start < sorted.length; start += perStrip) {
    const strip = sorted.slice(start, start + perStrip).sort(byY);
    for (let from = 0; from < strip.length; from += MAX_ENTRIES) groups.push(strip.slice(from, from + MAX_ENTRIES));
  }
  return groups;
}

const leafOf = <T extends Box>(items: T[]): Node<T> => ({ ...bounds(items), leaf: true, items });
const branchOf = <T extends Box>(items: Node<T>[]): Node<T> => ({ ...bounds(items), leaf: false, items });

function halves<I extends Box>(items: I[]): [I[], I[]] {
  let best: { cost: number; sorted: I[]; at: number } | null = null;
  for (const order of [byX, byY]) {
    const sorted = [...items].sort(order);
    for (let at = MIN_ENTRIES; at <= sorted.length - MIN_ENTRIES; at += 1) {
      const cost = area(bounds(sorted.slice(0, at))) + area(bounds(sorted.slice(at)));
      if (!best || cost < best.cost) best = { cost, sorted, at };
    }
  }
  const { sorted, at } = best!;
  return [sorted.slice(0, at), sorted.slice(at)];
}

function split<T extends Box>(node: Node<T>): [Node<T>, Node<T>] {
  if (node.leaf) {
    const [a, b] = halves(node.items);
    return [leafOf(a), leafOf(b)];
  }
  const [a, b] = halves(node.items);
  return [branchOf(a), branchOf(b)];
}

export class RTree<T extends Box> {
  private root: Node<T> = leafOf<T>([]);

  load(items: T[]) {
    let level = tiles(items).map((group) => leafOf(group));
    while (level.length > 1) level = tiles(level).map((group) => branchOf(group));
    this.root = level[0] ?? leafOf<T>([]);
  }

  bounds(): Box | null {
    return this.root.items.length ? this.root : null;
  }

  search(area: Box, out: T[] = []): T[] {
    this.collect(this.root, area, out);
    return out;
  }

  insert(item: T) {
    const sibling = this.place(this.root, item);
    if (sibling) this.root = branchOf(sibling);
  }

  remove(item: T): boolean {
    const removed = this.take(this.root, item);
    while (!this.root.leaf && this.root.items.length === 1) this.root = this.root.items[0]!;
    if (!this.root.items.length) this.root = leafOf<T>([]);
    return removed;
  }

  private collect(node: Node<T>, area: Box, out: T[]) {
    if (!intersects(node, area)) return;
    const whole = contains(area, node);
    if (node.leaf) {
      for (const item of node.items) if (whole || intersects(item, area)) out.push(item);
    } else {
      for (const child of node.items) this.collect(child, whole ? child : area, out);
    }
  }

  private place(node: Node<T>, item: T): [Node<T>, Node<T>] | null {
    grow(node, item);
    if (node.leaf) {
      node.items.push(item);
    } else {
      let target = node.items[0]!;
      let cost = Infinity;
      for (const child of node.items) {
        const next = enlargement(child, item);
        if (next < cost || (next === cost && area(child) < area(target))) {
          target = child;
          cost = next;
        }
      }
      const pair = this.place(target, item);
      if (pair) node.items.splice(node.items.indexOf(target), 1, ...pair);
    }
    return node.items.length > MAX_ENTRIES ? split(node) : null;
  }

  private take(node: Node<T>, item: T): boolean {
    if (!contains(node, item)) return false;
    if (node.leaf) {
      const at = node.items.indexOf(item);
      if (at < 0) return false;
      node.items.splice(at, 1);
    } else {
      const at = node.items.findIndex((child) => this.take(child, item));
      if (at < 0) return false;
      if (!node.items[at]!.items.length) node.items.splice(at, 1);
    }
    Object.assign(node, bounds(node.items));
    return true;
  }
}
