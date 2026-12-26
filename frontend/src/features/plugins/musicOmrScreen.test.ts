import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";

const folder = "plugins/labs/music-omr/pack/ui";
const source = (name: string) => readFileSync(`${folder}/${name}`, "utf8");

type Sound = [number, number, number, number, number, number, number];
type Bar = { number: number; page: number; place: [number, number, number, number] };
type Tools = {
  pitch(key: number): number;
  first(sounds: Sound[], quarter: number): number;
  sounding(sounds: Sound[], quarter: number): Sound[];
  playedBar(played: [number, number, number][], quarter: number): number;
  barAt(bars: Bar[], page: number, x: number, y: number): number;
};
const tools = new Function(`${source("player.js")}; return MusicPlayer;`)() as Tools;

const music = {
  sounds: [[0, 1, 69, 0, 0, 200, 100], [1, 2, 72, 0, 0, 300, 90], [3, 1, 69, 0, 0, 200, 100], [4, 2, 72, 0, 0, 300, 90], [6, 3, 60, 0, 1, 250, 130]] as Sound[],
  played: [[0, 0, 3], [0, 3, 3], [1, 6, 3]] as [number, number, number][],
  bars: [{ number: 1, page: 0, place: [100, 80, 600, 160] }, { number: 2, page: 1, place: [100, 80, 600, 160] }] as Bar[],
};
const facts = {
  id: "piece-1", title: "Song", pages: 2, staves: 1, bars: 2, notes: 3,
  doubts: [{ bar: 1, number: 2, page: 1, reasons: ["short", "guessed"], beats: 2.5, expected: 3 }],
};

describe("the player", () => {
  it("knows pitches, and which notes and bar sound at a time", () => {
    expect([69, 81, 57].map(tools.pitch)).toEqual([440, 880, 220]);
    expect([0, 0.5, 3, 99].map((quarter) => tools.first(music.sounds, quarter))).toEqual([0, 1, 2, 5]);
    expect(tools.sounding(music.sounds, 2.5).map(([, , key]) => key)).toEqual([72]);
    expect([-1, 0, 3, 5.9, 6].map((quarter) => tools.playedBar(music.played, quarter))).toEqual([-1, 0, 1, 1, 2]);
    expect([tools.barAt(music.bars, 0, 300, 60), tools.barAt(music.bars, 1, 300, 100), tools.barAt(music.bars, 0, 700, 100)]).toEqual([0, 1, -1]);
  });
});

describe("the music screen", () => {
  let clock = { currentTime: 0 };
  let rung: { tone: number; at: number; until: number }[] = [];
  let frames: FrameRequestCallback[] = [];
  const calls: { action: string; input: { id?: string; page?: number } }[] = [];

  class Speaker {
    destination = {};
    get currentTime() { return clock.currentTime; }
    createGain() {
      return { gain: { value: 0, setValueAtTime: vi.fn(), linearRampToValueAtTime: vi.fn(), setTargetAtTime: vi.fn() }, connect: vi.fn() };
    }
    createOscillator() {
      const own = { tone: 0, at: 0, until: 0 };
      rung.push(own);
      const frequency = { set value(tone: number) { own.tone = Math.round(tone); } };
      return { type: "", frequency, connect: vi.fn(), start: (at: number) => { own.at = at; }, stop: (until = 0) => { own.until = until; } };
    }
  }

  function open(pieces: object[]) {
    document.body.innerHTML = new DOMParser().parseFromString(source("index.html"), "text/html").body.innerHTML;
    const surface = Object.fromEntries(["clearRect", "drawImage", "fillRect", "beginPath", "arc", "stroke"].map((name) => [name, vi.fn()]));
    HTMLCanvasElement.prototype.getContext = vi.fn(() => surface) as never;
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frames.push(frame));
    vi.stubGlobal("AudioContext", Speaker);
    vi.stubGlobal("createImageBitmap", vi.fn(async () => ({})));
    const act = ({ action }: (typeof calls)[number]) => {
      if (action === "list") return { pieces };
      if (action === "open") return facts;
      if (action === "hear") return music;
      return { size: [1000, 1400], picture: btoa("picture"), heads: [[200, 100, 69, 0], [300, 90, 72, 1]] };
    };
    const port = {
      onmessage: null as null | ((event: { data: object }) => void),
      postMessage({ id, method, params }: { id: string; method: string; params?: (typeof calls)[number] }) {
        if (params?.action) calls.push(structuredClone(params));
        const result = method === "context.get" ? { language: "ko", theme: "dark" } : method === "action.run" ? { output: act(params!), files: 0 } : {};
        queueMicrotask(() => port.onmessage?.({ data: { id, ok: true, result } }));
      },
    };
    new Function(`${source("player.js")}\n${source("music.js")}`)();
    const hello = new MessageEvent("message", { data: { type: "lattice.plugin.connect" }, source: window.parent });
    Object.defineProperty(hello, "ports", { value: [port] });
    window.dispatchEvent(hello);
    return surface;
  }

  const settled = async () => { for (let turn = 0; turn < 8; turn += 1) await new Promise((resolve) => setTimeout(resolve, 0)); };
  const pass = async (seconds: number) => {
    clock.currentTime = seconds;
    frames.splice(0).forEach((frame) => frame(0));
    await settled();
  };
  const press = (id: string) => document.getElementById(id)!.click();
  const says = (id: string) => document.getElementById(id)!.textContent!;

  beforeEach(() => {
    clock = { currentTime: 0 };
    [rung, frames] = [[], []];
    calls.length = 0;
  });

  it("says what to do when there is no music", async () => {
    open([]);
    await settled();
    expect(says("state")).toContain("아직 곡이 없습니다");
    expect(document.querySelector<HTMLButtonElement>("#play")!.disabled).toBe(true);
  });

  it("lists the bars to look at, and plays from one on its page", async () => {
    open([{ id: "piece-1", title: "Song", pages: 2 }]);
    await settled();
    expect(says("state")).toBe("마디 2개, 음표 3개를 읽음 · 확인할 마디 1개");
    expect(says("doubts")).toBe("2마디: 박자가 모자람 (4분음표 3개 중 2.5개), 박자에 맞게 길이를 고침");
    document.querySelector<HTMLButtonElement>("#doubts button")!.click();
    await settled();
    expect(says("page-now")).toBe("2장 가운데 2장");
    expect(rung.map(({ tone }) => tone)).toEqual([262]);
  });

  it("plays repeats in time, turns the page and stops at the end", async () => {
    const surface = open([{ id: "piece-1", title: "Song", pages: 2 }]);
    await settled();
    document.querySelector<HTMLInputElement>("#speed")!.value = "60";
    press("play");
    expect(says("play")).toBe("멈춤");
    for (let second = 0; second < 7; second += 0.25) await pass(second);
    expect(rung.map(({ tone }) => tone)).toEqual([440, 523, 440, 523, 262]);
    expect(rung.map(({ at }) => Math.round(at * 100) / 100)).toEqual([0.06, 1.06, 3.06, 4.06, 6.06]);
    expect(calls.filter(({ action }) => action === "show").map(({ input }) => input.page)).toEqual([0, 1]);
    expect(surface.arc).toHaveBeenCalledWith(250 * 1.4, 130 * 1.4, 6, 0, 7);
    await pass(9.7);
    expect(says("play")).toBe("재생");
  });

  it("starts from a bar that is clicked and keeps its place when stopped", async () => {
    open([{ id: "piece-1", title: "Song", pages: 2 }]);
    await settled();
    const canvas = document.querySelector("canvas")!;
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 500, height: 700 }) as DOMRect;
    canvas.dispatchEvent(new MouseEvent("click", { clientX: 20, clientY: 600 }));
    expect(rung).toEqual([]);
    canvas.dispatchEvent(new MouseEvent("click", { clientX: 150, clientY: 60 }));
    expect(rung.map(({ tone }) => tone)).toEqual([440]);
    await pass(1.6);
    press("play");
    rung = [];
    press("play");
    await pass(2.1);
    expect(rung.map(({ tone }) => tone)).toEqual([440]);
  });
});
