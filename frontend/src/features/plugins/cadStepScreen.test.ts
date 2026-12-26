import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";

const folder = "plugins/labs/cad-step/pack/ui";
const source = (name: string) => readFileSync(`${folder}/${name}`, "utf8");

type Look = { yaw: number; pitch: number };
type View = {
  readLines(text: string, counts: number[]): Float32Array[];
  project(lines: Float32Array[], look: Look, middle: number[]): { flat: Float32Array[]; near: number; far: number };
  looks: Record<string, [number, number]>;
  readSize(text: string): number | string | null;
};

const view = new Function(`${source("view.js")}; return CadView;`)() as View;
const packed = (places: number[]) => btoa(String.fromCharCode(...new Uint8Array(new Float32Array(places).buffer)));
const edges = packed([0, 0, 0, 10, 0, 0, 10, 0, 0, 10, 4, 0, 10, 4, 0, 10, 4, 2]);

type Changes = { sizes: Record<string, unknown>; off: unknown[]; rounds: unknown[] };

const answer = (changes?: Changes) => ({
  id: "design-1", name: "Plate", editable: true, whole: true, counts: [2, 2, 2], places: edges,
  facts: {
    unit: "mm", count: 1, copies: changes?.rounds.length ? 1 : 2, volumes: [80], lowest: [5, 5, 5], highest: [15, 9, 7], sound: true, idle: [], left_out: { colours: 3 },
    bodies: [{ name: "Plate", filled: true, faces: 7, edges: 15, corners: 10, hollows: 0, through: 1 }],
    checks: { loose_edges: 0, turned_edges: 0, open_outlines: 0, corners_beside: 0, farthest: 0 },
  },
  tree: {
    parameters: [{ name: "wide", formula: null, value: 10 }, { name: "deep", formula: "wide / 2 - 1", value: 4 }],
    parts: [{
      name: "Plate", kind: "stacked", minus: ["Pin"], rounds: [{ name: "soft", kind: "round", off: changes?.rounds.length === 1 }],
      features: [{ name: "base", work: "add", off: false }, { name: "hole", work: "cut", off: changes?.off.length === 1 }],
    }],
    places: ["Plate", "second plate"],
  },
});

describe("the view of a model", () => {
  const lines = view.readLines(edges, [2, 2, 2]);
  const seen = (name: string) => {
    const [yaw, pitch] = view.looks[name]!;
    const { flat } = view.project(lines, { yaw, pitch }, [5, 2, 1]);
    return flat.map((line) => [line[3]! - line[0]!, line[4]! - line[1]!].map((value) => Math.round(value * 1000) / 1000 + 0));
  };

  it("shows width, depth and height the way a drawing does", () => {
    expect(seen("front")).toEqual([[10, 0], [0, 0], [0, 2]]);
    expect(seen("top")).toEqual([[10, 0], [0, 4], [0, 0]]);
    expect(seen("right")).toEqual([[0, 0], [4, 0], [0, 2]]);
  });

  it("knows a number from a formula", () => {
    expect([" 12.5 ", "3,5", "wide / 2", " "].map(view.readSize)).toEqual([12.5, 3.5, "wide / 2", null]);
  });
});

describe("the CAD screen", () => {
  const calls: { action: string; input: { id?: string; changes?: Changes } }[] = [];
  let frames: FrameRequestCallback[] = [];

  function open(models: { id: string; name: string; editable: boolean }[]) {
    document.body.innerHTML = new DOMParser().parseFromString(source("index.html"), "text/html").body.innerHTML;
    const surface = { clearRect: vi.fn(), beginPath: vi.fn(), stroke: vi.fn(), moveTo: vi.fn(), lineTo: vi.fn() };
    HTMLCanvasElement.prototype.getContext = vi.fn(() => surface) as never;
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
    const act = ({ action, input }: (typeof calls)[number]) => {
      if (action === "list") return { models };
      if (input.changes?.sizes.wide === 0) return { id: "design-1", name: "Plate", problem: "Plate: base: too thin" };
      return answer(input.changes);
    };
    const port = {
      onmessage: null as null | ((event: { data: object }) => void),
      postMessage({ id, method, params }: { id: string; method: string; params?: (typeof calls)[number] }) {
        if (params?.action) calls.push(structuredClone(params));
        const result = method === "context.get" ? { language: "ko", theme: "dark" } : method === "action.run" ? { output: act(params!), files: 0 } : {};
        queueMicrotask(() => port.onmessage?.({ data: { id, ok: true, result } }));
      },
    };
    new Function(`${source("view.js")}\n${source("cad.js")}`)();
    const hello = new MessageEvent("message", { data: { type: "lattice.plugin.connect" }, source: window.parent });
    Object.defineProperty(hello, "ports", { value: [port] });
    window.dispatchEvent(hello);
    return surface;
  }

  const settled = async () => {
    for (let turn = 0; turn < 8; turn += 1) {
      await new Promise((resolve) => setTimeout(resolve, 0));
      frames.splice(0).forEach((frame) => frame(0));
    }
  };
  const says = (id: string) => document.getElementById(id)!.textContent!;
  const fields = () => [...document.querySelectorAll<HTMLInputElement>("#tree input")];
  const type = (index: number, value: string) => {
    fields()[index]!.value = value;
    fields()[index]!.dispatchEvent(new Event("change"));
  };
  const save = () => document.getElementById("save") as HTMLButtonElement;

  beforeEach(() => { calls.length = 0; });

  it("draws a design, tries changes and saves them only when asked", async () => {
    const surface = open([{ id: "design-1", name: "Plate", editable: true }]);
    await settled();
    expect(calls.map(({ action }) => action)).toEqual(["list", "draw"]);
    expect(surface.lineTo).toHaveBeenCalledTimes(3);
    expect(says("facts")).toMatch(/10 × 4 × 2 mm.*부피 80 mm³.*관통 구멍 1개.*부품 2개를 배치했습니다.*닫혀 있습니다.*색 3/);
    expect(says("features")).toContain("− Pin");
    expect([...document.querySelectorAll("#places li")].map((item) => item.textContent)).toEqual(["Plate", "second plate"]);
    expect(says("sizes")).toBe("widedeep= 4");
    expect(save().disabled).toBe(true);

    type(0, "12");
    await settled();
    const hole = fields()[3]!;
    hole.checked = false;
    hole.dispatchEvent(new Event("change"));
    await settled();
    const soft = fields()[4]!;
    soft.checked = false;
    soft.dispatchEvent(new Event("change"));
    await settled();
    const changes = { sizes: { wide: 12 }, off: [[0, 1, true]], rounds: [[0, 0, true]] };
    expect(calls.at(-1)).toEqual({ action: "draw", input: { id: "design-1", changes } });
    expect(says("state")).toBe("아직 저장하지 않았습니다.");
    save().click();
    await settled();
    expect(calls.slice(-2)).toEqual([{ action: "change", input: { id: "design-1", changes } }, { action: "draw", input: { id: "design-1" } }]);
    expect(says("state")).toBe("저장했습니다.");
  });

  it("keeps the last shape when a size does not fit, and says why", async () => {
    open([{ id: "design-1", name: "Plate", editable: true }]);
    await settled();
    type(0, "0");
    await settled();
    expect(says("state")).toContain("too thin");
    expect(save().disabled).toBe(true);
    expect(says("facts")).toContain("부피 80");
  });

  it("says what to do when there is no model", async () => {
    open([]);
    await settled();
    expect(says("state")).toContain("STEP 파일 추가");
  });
});
