import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { CanvasSources } from "@/api/canvas";
import { BrainPage } from "@/pages/Brain";
import { useAppStore } from "@/store/appStore";
import { ok, renderPage } from "@/test/renderPage";
import { MAX_CARDS, parseBoard } from "./board";
import { clipText } from "./drawBoard";
import KnowledgeCanvas, { SAVE_DELAY_MS, storageKey } from "./KnowledgeCanvas";

type Call = [string, ...unknown[]];
let calls: Call[];
let frames: FrameRequestCallback[];
let time = 0;
const size = { width: 800, height: 600 };

function fakeContext() {
  const target: Record<string, unknown> = { font: "" };
  return new Proxy(target, {
    get: (_, key: string) => {
      if (key === "measureText") return (text: string) => ({ width: text.length * 7 });
      if (key in target) return target[key];
      return (...args: unknown[]) => { calls.push([key, ...args]); };
    },
    set: (_, key: string, value) => {
      target[key] = value;
      return true;
    },
  });
}

const graph = {
  nodes: [
    { id: "a", title: "Alpha", type: "concept", summary: "first" },
    { id: "b", title: "Beta", type: "concept", summary: "second" },
    { id: "pic", title: "Photo", type: "image" },
  ],
  edges: [{ source: "a", target: "b" }],
};
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const board = () => screen.getByRole("application", { name: "Infinite knowledge canvas" });
const status = () => screen.getByRole("status").textContent;
const flush = () => act(() => {
  time += 20;
  frames.splice(0).forEach((callback) => callback(time));
});
const drawn = () => {
  calls = [];
  flush();
  return calls;
};
const texts = () => drawn().filter(([name]) => name === "fillText").map(([, text]) => text);
const saved = () => parseBoard(localStorage.getItem(storageKey(null))!)!;
const camera = () => drawn().filter(([name]) => name === "setTransform").at(-1)!.slice(1) as number[];

function pointer(type: string, x: number, y: number, more: object = {}) {
  const event = new MouseEvent(type, { bubbles: true, clientX: x, clientY: y, button: 0, ...more });
  Object.defineProperty(event, "pointerId", { value: (more as { pointerId?: number }).pointerId ?? 1 });
  fireEvent(board(), event);
}
const drag = (from: [number, number], to: [number, number]) => {
  pointer("pointerdown", ...from);
  pointer("pointermove", from[0] + 1, from[1]);
  pointer("pointermove", (from[0] + to[0]) / 2, (from[1] + to[1]) / 2);
  pointer("pointermove", ...to);
  pointer("pointerup", ...to);
};

function open(sources?: CanvasSources) {
  const view = render(<StrictMode><KnowledgeCanvas graph={graph} language="en" sources={sources} /></StrictMode>);
  flush();
  return view;
}

beforeEach(() => {
  calls = [];
  frames = [];
  useAppStore.setState({ language: "en", workspaceId: null, theme: "dark" });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((() => fakeContext()) as never);
  vi.spyOn(HTMLCanvasElement.prototype, "clientWidth", "get").mockImplementation(() => size.width);
  vi.spyOn(HTMLCanvasElement.prototype, "clientHeight", "get").mockImplementation(() => size.height);
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => frames.push(callback));
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => { frames = []; });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("places graph knowledge with its connections and saves it for the next visit", async () => {
  const first = open();
  expect(status()).toMatch("0 cards, 0 connections");
  click("Place all 3 results");
  expect(status()).toMatch("3 cards, 1 connections");
  expect(texts()).toEqual(expect.arrayContaining(["Alpha", "Beta", "Photo", "Knowledge", "Media", "first"]));
  await waitFor(() => expect(status()).toMatch("Saved in this browser."), { timeout: SAVE_DELAY_MS * 4 });
  expect(saved().cards.size).toBe(3);
  click("Undo");
  expect(status()).toMatch("0 cards");
  click("Redo");
  click("Place Alpha");
  expect(status()).toMatch("3 cards");
  first.unmount();
  open();
  expect(status()).toMatch("3 cards, 1 connections");
  expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
});

it("finds, picks, connects, moves and removes cards by pointer and keyboard", () => {
  open();
  click("Place Alpha");
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "alp" } });
  expect(screen.queryByRole("button", { name: "Place Beta" })).toBeNull();
  click("Go to Alpha");
  expect(screen.getByRole("button", { name: "Take off 1 selected" })).toBeEnabled();
  drag([400, 300], [400, 100]);
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } });
  click("Place Beta");
  expect(status()).toMatch("2 cards, 1 connections");
  pointer("pointerdown", 400, 100, { shiftKey: true });
  pointer("pointerup", 400, 100);
  expect(screen.getByRole("button", { name: "Connect two cards" })).toBeDisabled();
  pointer("pointerdown", 400, 100, { shiftKey: true });
  pointer("pointerdown", 10, 10, { pointerId: 2 });
  pointer("pointermove", 10, 10, { pointerId: 2 });
  pointer("pointerup", 10, 10, { pointerId: 2 });
  pointer("pointerup", 400, 100);
  pointer("pointerdown", 400, 300, { shiftKey: true });
  pointer("pointerup", 400, 300);
  click("Disconnect");
  expect(status()).toMatch("0 connections");
  click("Connect two cards");
  expect(status()).toMatch("1 connections");
  expect(drawn().filter(([name]) => name === "strokeRect")).toHaveLength(4);
  pointer("pointerdown", 5, 5, { shiftKey: true });
  pointer("pointerup", 5, 5);
  fireEvent.keyDown(board(), { key: "ArrowRight" });
  fireEvent.keyDown(board(), { key: "ArrowUp" });
  click("Undo");
  click("Undo");
  fireEvent.keyDown(board(), { key: "Escape" });
  pointer("pointerdown", 400, 300);
  pointer("pointerup", 400, 300);
  pointer("pointerdown", 400, 300, { button: 2 });
  click("Take off 1 selected");
  expect(status()).toMatch("1 cards, 0 connections");
  pointer("pointerdown", 400, 100);
  pointer("pointerup", 400, 100);
  pointer("pointerdown", 5, 5);
  pointer("pointerup", 5, 5);
  fireEvent.keyDown(board(), { key: "Delete" });
  expect(status()).toMatch("1 cards");
  click("Undo");
  expect(status()).toMatch("2 cards, 1 connections");
});

it("saves a drag that is still going when the canvas closes", () => {
  const { unmount } = open();
  click("Place Alpha");
  const before = [...saved0().values()][0]!;
  pointer("pointerdown", 400, 300);
  fireEvent.keyDown(board(), { key: "ArrowRight" });
  pointer("pointermove", 500, 350);
  unmount();
  const after = [...saved().cards.values()][0]!;
  expect([after.minX - before.minX, after.minY - before.minY]).toEqual([100, 50]);
});

function saved0() {
  fireEvent(window, new Event("pagehide"));
  return saved().cards;
}

it("pans and zooms around the pointer and lowers detail when zoomed out", () => {
  open();
  click("Place all 3 results");
  const [scale, , , , x, y] = camera();
  fireEvent.wheel(board(), { deltaX: 30, deltaY: 10 });
  expect(camera().slice(4)).toEqual([x! - 30, y! - 10]);
  fireEvent.wheel(board(), { deltaY: 1, deltaMode: 1 });
  expect(camera()[5]).toBe(y! - 26);
  drag([5, 5], [45, 25]);
  expect(camera().slice(4)).toEqual([x! + 10, y! - 6]);
  fireEvent.keyDown(board(), { key: "ArrowLeft" });
  fireEvent.keyDown(board(), { key: "ArrowDown" });
  expect(camera().slice(4)).toEqual([x! + 70, y! - 66]);
  fireEvent.wheel(board(), { deltaY: -10, ctrlKey: true, clientX: 0, clientY: 0 });
  const zoomed = camera();
  expect(zoomed[0]).toBeCloseTo(scale! * Math.exp(0.1));
  expect(zoomed[4]).toBeCloseTo((x! + 70) * Math.exp(0.1));
  click("Zoom in");
  click("Zoom out");
  click("Show all");
  expect(camera()).toEqual([scale, 0, 0, scale, x, y]);
  for (let i = 0; i < 4; i += 1) fireEvent.keyDown(board(), { key: "-" });
  expect(texts()).toEqual(["Alpha", "Beta", "Photo"]);
  for (let i = 0; i < 3; i += 1) fireEvent.keyDown(board(), { key: "-" });
  expect(texts()).toEqual([]);
  fireEvent.keyDown(board(), { key: "+" });
  fireEvent.keyDown(board(), { key: "=" });
  fireEvent.keyDown(board(), { key: "0" });
  fireEvent.keyDown(board(), { key: "q" });
  expect(texts()).toContain("Alpha");
  act(() => useAppStore.setState({ theme: "light" }));
  expect(frames).toHaveLength(1);
});

it("keeps a passage as a live reference and shows what its source says", async () => {
  const images: Array<{ onload?: () => void; onerror?: () => void; src?: string }> = [];
  vi.stubGlobal("Image", class { constructor() { images.push(this as never); } });
  const segments = vi.fn(async (refs) => [{ ref: refs[0], state: "superseded" as const, title: "Chapter 2", excerpt: "Quoted text" }]);
  const media = vi.fn(async () => [
    { asset_id: "pic", media_type: "image/png", thumbnail_url: "http://127.0.0.1:4825/t.png" },
    { asset_id: "other", media_type: "image/png", thumbnail_url: "http://127.0.0.1:4825/broken.png" },
    { asset_id: "third", media_type: "audio/mpeg", thumbnail_url: null },
  ]);
  const sources = { segments, media };
  open(sources);
  click("Place the passage");
  expect(status()).toMatch("0 cards");
  for (const [label, value] of [["Document ID", "doc "], ["Document revision", "r7"], ["Passage ID", "p3"]]) {
    fireEvent.change(screen.getByRole("textbox", { name: label }), { target: { value } });
  }
  click("Place the passage");
  await waitFor(() => expect(segments).toHaveBeenCalledWith([{ document_id: "doc", revision: "r7", segment_id: "p3" }]));
  await act(async () => {});
  expect(texts()).toEqual(expect.arrayContaining([expect.stringMatching("^Passage · newer"), "Chapter 2", "Quoted text"]));
  click("Place Photo");
  await waitFor(() => expect(images).toHaveLength(2));
  await act(async () => {
    images[0]!.onload!();
    images[1]!.onerror!();
  });
  expect(drawn().filter(([name]) => name === "drawImage")).toHaveLength(1);
  expect(segments).toHaveBeenCalledTimes(1);
  expect(localStorage.getItem(storageKey(null)) ?? "").not.toMatch("Quoted text");
});

it("says when a source fails and ignores answers after closing", async () => {
  const offline = () => Promise.reject(new Error("offline"));
  localStorage.setItem(storageKey(null), JSON.stringify({
    schema: "lattice.canvas.v1",
    cards: [
      { x: 0, y: 0, kind: "segment", ref: { document_id: "d", revision: "r", segment_id: "s" } },
      { x: 0, y: 200, kind: "media", assetId: "m", title: "" },
      { x: 0, y: 400, kind: "node", nodeId: "bare" },
    ],
    links: [],
  }));
  const first = open({ segments: offline, media: offline });
  await waitFor(() => expect(status()).toMatch("Some sources could not be loaded."));
  fireEvent.keyDown(board(), { key: "0" });
  expect(texts()).toEqual(expect.arrayContaining([expect.stringMatching("^Passage · source"), "d @ r # s", "m", "bare"]));
  first.unmount();
  let answer = () => {};
  let refuse = () => {};
  const second = open({
    segments: () => new Promise((resolve) => { answer = () => resolve([]); }),
    media: () => new Promise((_, reject) => { refuse = () => reject(new Error("late")); }),
  });
  second.unmount();
  await act(async () => {
    answer();
    refuse();
  });
});

it("keeps an unreadable board aside and reports storage trouble", async () => {
  localStorage.setItem(storageKey(null), "{broken");
  const first = open();
  expect(status()).toMatch("could not be read");
  expect(localStorage.getItem(`${storageKey(null)}.damaged`)).toBe("{broken");
  const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota"); });
  click("Place Alpha");
  act(() => { fireEvent(window, new Event("pagehide")); });
  expect(status()).toMatch("no room left");
  write.mockRestore();
  first.unmount();
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
  open();
  expect(status()).toMatch("could not be read");
});

it("fits the board once the canvas gets a size and follows later sizes", () => {
  const observers: Array<() => void> = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: () => void) { observers.push(callback); }
    observe() {}
    disconnect() {}
  });
  size.width = 0;
  open();
  size.width = 800;
  act(() => observers.at(-1)!());
  fireEvent.keyDown(board(), { key: "ArrowLeft" });
  const moved = camera();
  expect(moved.slice(4)).toEqual([460, 300]);
  size.width = 500;
  act(() => observers.at(-1)!());
  fireEvent.keyDown(board(), { key: "Escape" });
  expect(camera()).toEqual(moved);
  size.width = 800;
});

it("says when the board is full", () => {
  const nodes = Array.from({ length: MAX_CARDS + 1 }, (_, index) => ({ id: `n${index}`, type: "concept" }));
  render(<KnowledgeCanvas graph={{ nodes }} language="en" />);
  click(`Place all ${MAX_CARDS + 1} results`);
  expect(status()).toMatch("only some cards were placed");
});

it("explains when the browser cannot draw", () => {
  vi.mocked(HTMLCanvasElement.prototype.getContext).mockReturnValue(null);
  render(<KnowledgeCanvas graph={graph} language="en" />);
  expect(status()).toBe("This browser cannot draw the canvas.");
});

it("shortens text to the width and bounds its cache", () => {
  const context = { font: "f", measureText: (text: string) => ({ width: Array.from(text).length * 10 }) } as never;
  expect(clipText(context, "가나다라마바", 40)).toBe("가나다…");
  expect(clipText(context, "가나다", 40)).toBe("가나다");
  for (let i = 0; i < 5001; i += 1) clipText(context, String(i), 1000);
  expect(clipText(context, "가나다라마바", 40)).toBe("가나다…");
});

it("opens from the memory page and returns", async () => {
  renderPage(<BrainPage />, { language: "en", api: { graph: ok(graph) } });
  fireEvent.click(await screen.findByTestId("open-knowledge-canvas"));
  expect(window.location.hash).toBe("#/brain/canvas");
  await screen.findByTestId("knowledge-canvas");
  expect(screen.getByRole("heading", { name: "Knowledge canvas" })).toBeTruthy();
  expect(screen.getByRole("button", { name: "Place Alpha" })).toBeTruthy();
  window.location.hash = "";
});

it("opens straight from its address", async () => {
  renderPage(<BrainPage initialTab="canvas" />, { language: "en", api: { graph: ok(graph) } });
  await screen.findByTestId("knowledge-canvas");
});
