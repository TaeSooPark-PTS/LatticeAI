import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";

const folder = "plugins/labs/point-cloud/pack/ui";
const source = (name: string) => readFileSync(`${folder}/${name}`, "utf8");

type Node = { level: number; width: number; count: number; start: number[]; parent: number; children: number[] };
type Tile = { count: number; at: Float32Array; tint: Uint32Array; mode: string };
type View = {
  readTree(text: string, step: number): Node[];
  camera(eye: { target: number[]; distance: number; yaw: number; pitch: number }, width: number, height: number): object;
  choose(nodes: Node[], view: object, budget: number): { chosen: number[]; points: number; spacing: Map<number, number> };
  decode(text: string, node: Node): Tile;
  tint(tile: Tile, mode: string, facts: object): void;
  paper(width: number, height: number): { colour: Uint32Array; depth: Float32Array };
  draw(page: object, tiles: { tile: Tile; apart: number }[], view: object, background: number): void;
  pick(page: object, view: object, left: number, top: number): number[] | null;
  Tiles: new (most: number) => { points: number; get(index: number): Tile | undefined; put(index: number, tile: Tile, needed: Set<number>): void };
};

const view = new Function(`${source("view.js")}; return CloudView;`)() as View;
const text = (bytes: number[] | Uint8Array) => btoa(String.fromCharCode(...bytes));

const HALF = 2 ** 20;
const root = text([0b1000_0001, 2, 0, 0, 1, 0, 0, 1, 0]);
const point = (place: number[], paint: number[]) => [...place.flatMap((value) => [value & 255, (value >> 8) & 255, value >> 16]), ...paint];
const facts = {
  format: "PLY", paint: "colour", points: 4, kept: 4, left_out: 0, triangles: 0, laid: 0, merged: 0,
  lowest: [100, 200, 0], highest: [116, 216, 16], strongest: 9, frame: { origin: [100, 200, 0], step: 16 / 2 ** 21 }, exact: true, classes: [2],
};
const tiles: Record<number, string> = {
  0: text([...point([HALF, HALF, HALF], [200, 10, 20, 2]), ...point([0, 0, 0], [1, 2, 3, 2])]),
  1: text(point([0, 0, 0], [4, 5, 6, 2])),
  2: text(point([HALF / 2, HALF / 2, HALF / 2], [7, 8, 9, 2])),
};
const eye = { target: [8, 8, 8], distance: 30, yaw: 0.4, pitch: 0.5 };

describe("the view of a point cloud", () => {
  const nodes = view.readTree(root, facts.frame.step);
  const camera = view.camera(eye, 200, 100);

  it("reads the tree and puts the points of a tile where they belong", () => {
    expect(nodes.map(({ level, width, parent }) => [level, width, parent])).toEqual([[0, 16, -1], [1, 8, 0], [1, 8, 0]]);
    expect(nodes[2]?.start).toEqual([8, 8, 8]);
    expect([...view.decode(tiles[2]!, nodes[2]!).at]).toEqual([12, 12, 12]);
  });

  it("takes near tiles first, stays inside the budget and leaves out what is behind the eye", () => {
    expect(view.choose(nodes, camera, 100).chosen.sort()).toEqual([0, 1, 2]);
    expect(view.choose(nodes, camera, 3).points).toBe(3);
    expect(view.choose(nodes, view.camera({ ...eye, target: [8, 8, 900] }, 200, 100), 100).chosen).toEqual([]);
  });

  it("draws the nearest point of a pixel and finds its place again", () => {
    const tile = view.decode(tiles[0]!, nodes[0]!);
    view.tint(tile, "colour", facts);
    const page = view.paper(200, 100);
    view.draw(page, [{ tile, apart: 0.1 }], camera, 7);
    const reds = [...page.colour].filter((colour) => colour !== 7).map((colour) => colour & 255);
    expect(Math.max(...reds)).toBeGreaterThan(60);
    expect(page.colour[0]).toBe(7);
    const place = view.pick(page, camera, 101, 51)!;
    place.forEach((value) => expect(Math.abs(value - 8)).toBeLessThan(0.4));
    expect(view.pick(page, camera, 5, 5)).toBeNull();
  });

  it("holds no more points than it may, and keeps the tiles in use", () => {
    const store = new view.Tiles(3);
    const two = view.decode(tiles[0]!, nodes[0]!);
    const one = view.decode(tiles[1]!, nodes[1]!);
    store.put(0, two, new Set());
    store.put(1, one, new Set([0]));
    store.put(2, one, new Set([0, 1, 2]));
    expect([store.points, store.get(2)]).toEqual([3, undefined]);
    store.put(2, one, new Set([0, 2]));
    expect([store.points, store.get(1)]).toEqual([3, undefined]);
    expect(store.get(0)).toBe(two);
  });
});

describe("the point cloud screen", () => {
  const calls: { action: string; input: { tiles?: number[] } }[] = [];
  let frames: FrameRequestCallback[] = [];

  function open(clouds: { id: string; name: string }[], broken = false) {
    document.body.innerHTML = new DOMParser().parseFromString(source("index.html"), "text/html").body.innerHTML;
    const surface = { putImageData: vi.fn(), beginPath: vi.fn(), stroke: vi.fn(), arc: vi.fn(), moveTo: vi.fn(), lineTo: vi.fn() };
    HTMLCanvasElement.prototype.getContext = vi.fn(() => surface) as never;
    HTMLCanvasElement.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, width: 960, height: 540 }) as DOMRect;
    vi.stubGlobal("ImageData", class {});
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
    const answers: Record<string, (input: { tiles?: number[] }) => object> = {
      list: () => ({ clouds }),
      open: () => ({ id: "a", facts, tree: root }),
      tiles: (input) => ({ tiles: input.tiles!.map((tile) => ({ tile, points: tiles[tile] })) }),
    };
    const port = {
      onmessage: null as null | ((event: { data: object }) => void),
      postMessage({ id, method, params }: { id: string; method: string; params?: { action: string; input: object } }) {
        if (params?.action) calls.push(params);
        const result = method === "context.get" ? { language: "ko", theme: "dark" }
          : method === "action.run" ? { output: answers[params!.action]!(params!.input), files: 0 } : {};
        const fails = broken && params?.action === "tiles";
        queueMicrotask(() => port.onmessage?.({ data: fails ? { id, ok: false, error: "no" } : { id, ok: true, result } }));
      },
    };
    new Function(`${source("view.js")}\n${source("cloud.js")}`)();
    const hello = new MessageEvent("message", { data: { type: "lattice.plugin.connect" }, source: window.parent });
    Object.defineProperty(hello, "ports", { value: [port] });
    window.dispatchEvent(hello);
    return surface;
  }

  const drawn = async () => {
    for (let turn = 0; turn < 8; turn += 1) {
      await new Promise((resolve) => setTimeout(resolve, 0));
      frames.splice(0).forEach((frame) => frame(0));
    }
  };
  const says = (id: string) => document.getElementById(id)!.textContent;

  beforeEach(() => { calls.length = 0; });

  it("loads the tiles it needs once, shows them and measures between two points", async () => {
    const surface = open([{ id: "a", name: "yard" }]);
    await drawn();
    expect(calls.map(({ action }) => action)).toEqual(["list", "open", "tiles"]);
    expect(calls[2]!.input.tiles!.sort()).toEqual([0, 1, 2]);
    expect(says("state")).toBe("4개 점 가운데 4개 표시");
    expect(surface.putImageData).toHaveBeenCalled();
    expect(document.documentElement.dataset.theme).toBe("dark");

    const canvas = document.getElementById("page")!;
    canvas.setPointerCapture = vi.fn();
    const click = (x: number, y: number) => ["pointerdown", "pointerup"].forEach((kind) =>
      canvas.dispatchEvent(new MouseEvent(kind, { clientX: x, clientY: y, bubbles: true })));
    click(480, 270);
    expect(says("places")).toMatch(/^점: 108(\.\d+)?, 208(\.\d+)?, 8/);
    click(480, 270);
    expect(says("places")).toContain("거리: 0");
  });

  it("says what to do when there is no cloud, and when a tile does not come", async () => {
    open([]);
    await drawn();
    expect(says("state")).toContain("점군 추가");
    open([{ id: "a", name: "yard" }], true);
    await drawn();
    expect(says("state")).toContain("불러오지 못했습니다");
    expect(calls.filter(({ action }) => action === "tiles")).toHaveLength(1);
  });
});
