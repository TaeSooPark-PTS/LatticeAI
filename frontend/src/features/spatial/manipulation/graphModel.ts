import type { Brain3DEdgeInput, Brain3DPoint } from "@/features/brain3d/brainGrowth";

export type ModelNode = { point: Brain3DPoint; cluster: string; time: number };
export type TimeRange = [from: number, to: number];

const SELECTED_SIZE = 1.7;
const SPREAD = 2.4;
const REFERENCE_COUNT = 1500;

export class GraphModel {
  readonly count: number;
  readonly position: Float32Array;
  readonly size: Float32Array;
  readonly color: Float32Array;
  readonly shown: Uint8Array;
  readonly clusters: string[] = [];
  readonly selected = new Set<number>();
  readonly timeBounds: TimeRange | null;
  readonly undated: number;
  readonly links: Uint32Array;
  separation = 0;
  range: TimeRange | null = null;
  private cluster: Uint32Array;
  private centers: Float32Array;
  private spread = new Set<number>();
  private home: Float32Array;
  private offset: Float32Array;
  private base: Float32Array;
  private tint: Float32Array;
  private leader: Uint32Array;
  private groups = new Map<number, number[]>();

  constructor(readonly nodes: ModelNode[], edges: Brain3DEdgeInput[], private highlight: readonly [number, number, number]) {
    const count = nodes.length;
    this.count = count;
    this.position = new Float32Array(count * 3);
    this.home = new Float32Array(count * 3);
    this.offset = new Float32Array(count * 3);
    this.color = new Float32Array(count * 3);
    this.tint = new Float32Array(count * 3);
    this.size = new Float32Array(count);
    this.base = new Float32Array(count);
    this.shown = new Uint8Array(count);
    this.cluster = new Uint32Array(count);
    this.leader = Uint32Array.from({ length: count }, (_, index) => index);
    const names = new Map<string, number>();
    const members: number[] = [];
    const sums: number[] = [];
    const shrink = Math.min(1, Math.cbrt(REFERENCE_COUNT / Math.max(1, count)));
    let from = Infinity;
    let to = -Infinity;
    let undated = 0;
    nodes.forEach(({ point, cluster, time }, index) => {
      let id = names.get(cluster);
      if (id === undefined) {
        id = names.size;
        names.set(cluster, id);
        this.clusters.push(cluster);
        members.push(0);
        sums.push(0, 0, 0);
      }
      this.cluster[index] = id;
      members[id]! += 1;
      this.home.set([point.x, point.y, point.z], index * 3);
      this.tint.set([(point.colorHex >> 16 & 255) / 255, (point.colorHex >> 8 & 255) / 255, (point.colorHex & 255) / 255], index * 3);
      this.base[index] = point.radius * shrink;
      sums[id * 3]! += point.x;
      sums[id * 3 + 1]! += point.y;
      sums[id * 3 + 2]! += point.z;
      if (Number.isFinite(time)) {
        from = Math.min(from, time);
        to = Math.max(to, time);
      } else {
        undated += 1;
      }
    });
    this.centers = Float32Array.from(sums, (sum, index) => sum / members[Math.floor(index / 3)]!);
    this.timeBounds = to > from ? [from, to] : null;
    this.undated = undated;
    const lookup = new Map(nodes.map(({ point }, index) => [point.id, index]));
    this.links = Uint32Array.from(edges.flatMap((edge) => {
      const a = lookup.get(edge.source);
      const b = lookup.get(edge.target);
      return a === undefined || b === undefined || a === b ? [] : [a, b];
    }));
    this.refresh();
  }

  get grouped() {
    return this.groups.size;
  }

  groupSize(index: number) {
    return this.groups.get(index)?.length ?? 1;
  }

  clusterOf(index: number) {
    return this.clusters[this.cluster[index]!]!;
  }

  isSpread(index: number) {
    return this.spread.has(this.cluster[index]!);
  }

  anchor(index: number) {
    return this.leader[index]!;
  }

  select(indexes: Iterable<number>) {
    this.selected.clear();
    for (const index of indexes) this.selected.add(index);
    this.refresh();
  }

  toggle(index: number) {
    if (!this.selected.delete(index)) this.selected.add(index);
    this.refresh();
  }

  slice(range: TimeRange | null) {
    this.range = range;
    this.refresh();
  }

  separate(amount: number) {
    this.separation = amount;
    this.refresh();
  }

  spreadSelected() {
    const clusters = new Set([...this.selected].map((index) => this.cluster[index]!));
    const open = [...clusters].some((id) => !this.spread.has(id));
    for (const id of clusters) {
      if (open) this.spread.add(id);
      else this.spread.delete(id);
    }
    if (open) this.dissolve((leader) => clusters.has(this.cluster[leader]!));
    this.refresh();
  }

  move(index: number, step: readonly [number, number, number]): number[] {
    const targets = this.selected.has(index) ? [...this.selected] : [index];
    for (const target of targets) {
      for (let axis = 0; axis < 3; axis += 1) this.position[target * 3 + axis]! += step[axis]!;
      for (const member of this.groups.get(target) ?? [target]) {
        for (let axis = 0; axis < 3; axis += 1) this.offset[member * 3 + axis]! += step[axis]!;
      }
    }
    return targets;
  }

  groupSelected() {
    const members = [...this.selected].flatMap((index) => this.groups.get(index) ?? [index]);
    if (members.length < 2) return;
    this.gather(members);
    this.select([this.leader[members[0]!]!]);
  }

  groupClusters() {
    const members: number[][] = this.clusters.map(() => []);
    this.groups.clear();
    for (let index = 0; index < this.count; index += 1) {
      this.leader[index] = index;
      members[this.cluster[index]!]!.push(index);
    }
    for (const list of members) if (list.length > 1) this.gather(list);
    this.spread.clear();
    this.select([]);
  }

  ungroup() {
    const chosen = [...this.selected].filter((index) => this.groups.has(index));
    const freed = chosen.flatMap((index) => this.groups.get(index)!);
    if (chosen.length) this.dissolve((leader) => this.selected.has(leader));
    else this.dissolve(() => true);
    this.select(freed);
  }

  reset() {
    this.offset.fill(0);
    this.spread.clear();
    this.separation = 0;
    this.range = null;
    this.dissolve(() => true);
    this.select([]);
  }

  private gather(members: number[]) {
    const first = members[0]!;
    for (const member of members) {
      this.groups.delete(member);
      this.leader[member] = first;
    }
    this.groups.set(first, members);
  }

  private dissolve(match: (leader: number) => boolean) {
    for (const [leader, members] of [...this.groups]) {
      if (!match(leader)) continue;
      this.groups.delete(leader);
      for (const member of members) this.leader[member] = member;
    }
  }

  private inRange(index: number) {
    if (!this.range) return true;
    const { time } = this.nodes[index]!;
    return time >= this.range[0] && time <= this.range[1];
  }

  refresh() {
    const { position, home, offset, centers, cluster } = this;
    for (let index = 0; index < this.count; index += 1) {
      const id = cluster[index]!;
      const spread = this.spread.has(id) ? SPREAD : 1;
      for (let axis = 0; axis < 3; axis += 1) {
        const at = index * 3 + axis;
        const center = centers[id * 3 + axis]!;
        position[at] = center * (1 + this.separation) + (home[at]! - center) * spread + offset[at]!;
      }
      this.size[index] = this.base[index]!;
      this.shown[index] = Number(this.leader[index] === index && this.inRange(index));
    }
    this.color.set(this.tint);
    for (const [leader, members] of this.groups) this.placeGroup(leader, members);
    for (const index of [...this.selected]) {
      if (!this.shown[index]) {
        this.selected.delete(index);
        continue;
      }
      this.size[index]! *= SELECTED_SIZE;
      this.color.set(this.highlight, index * 3);
    }
  }

  private placeGroup(leader: number, members: number[]) {
    const sum = [0, 0, 0];
    let volume = 0;
    let visible = 0;
    for (const member of members) {
      if (!this.inRange(member)) continue;
      visible += 1;
      volume += this.base[member]! ** 3;
      for (let axis = 0; axis < 3; axis += 1) sum[axis]! += this.position[member * 3 + axis]!;
    }
    this.shown[leader] = Number(visible > 0);
    if (!visible) return;
    this.position.set(sum.map((value) => value / visible), leader * 3);
    this.size[leader] = Math.cbrt(volume) * 1.4;
  }
}
