import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { canvasBoards, canvasSources, type CanvasBoardRecord, type CanvasBoards, type SegmentView } from "@/api/canvas";
import * as base from "@/api/base";
import { referencesApi, type StaleCopy } from "@/api/references";
import { useAppStore } from "@/store/appStore";
import { ok } from "@/test/renderPage";
import { Board, makeCard } from "./board";
import ConnectedCanvas from "./ConnectedCanvas";
import KnowledgeCanvas, { storageKey } from "./KnowledgeCanvas";
import { asideKey, markKey, PUSH_DELAY_MS } from "./useBoardSync";

const key = storageKey(null);
const graph = { nodes: [{ id: "a", title: "Alpha", type: "concept" }, { id: "b", title: "Beta", type: "concept" }], edges: [] };
const boardOf = (...ids: string[]) => JSON.stringify({
  schema: "lattice.canvas.v1",
  cards: ids.map((nodeId, index) => ({ x: index * 300, y: 0, kind: "node", nodeId, title: nodeId, detail: "" })),
  links: [],
});
const record = (version: number, content: string): CanvasBoardRecord => ({ board_id: "main", name: "", version, updated_at: "", content });
const offline = () => Promise.reject(new Error("offline"));
const mark = () => JSON.parse(localStorage.getItem(markKey(key)) ?? "null");
const remember = (version: number, changed: boolean) => localStorage.setItem(markKey(key), JSON.stringify({ version, changed }));
const click = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const state = () => screen.getByTestId("canvas-sync").dataset.state;
const cards = () => Number(/^\d+/.exec(screen.getByRole("status").textContent!)![0]);
const settle = () => act(async () => { await vi.advanceTimersByTimeAsync(0); });
const wait = () => act(async () => { await vi.advanceTimersByTimeAsync(PUSH_DELAY_MS + 100); });

function server(first: CanvasBoardRecord | null) {
  const held = { now: first };
  const boards = {
    load: vi.fn<CanvasBoards["load"]>(async () => held.now),
    save: vi.fn<CanvasBoards["save"]>(async (write) => {
      if (write.base_version !== (held.now?.version ?? 0)) return "conflict";
      held.now = record(write.base_version + 1, write.content);
      return { version: held.now.version };
    }),
  };
  return { held, boards };
}
async function open(boards: CanvasBoards) {
  const view = render(<KnowledgeCanvas graph={graph} language="en" boards={boards} />);
  await settle();
  return view;
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  localStorage.clear();
  useAppStore.setState({ language: "en", workspaceId: null, theme: "dark" });
  const context = new Proxy({} as Record<string, unknown>, {
    get: (target, name: string) => target[name] ?? ((text: string) => ({ width: String(text).length })),
    set: (target, name: string, value) => { target[name] = value; return true; },
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as never);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("stores the first board in the app and later changes over it", async () => {
  const { held, boards } = server(null);
  await open(boards);
  expect(state()).toBe("synced");
  expect(boards.save).not.toHaveBeenCalled();
  click("Place Alpha");
  await wait();
  expect(held.now!.version).toBe(1);
  expect(state()).toBe("synced");
  click("Place Beta");
  expect(state()).toBe("waiting");
  await wait();
  expect(state()).toBe("synced");
  expect(held.now!.version).toBe(2);
  expect(held.now!.content).toMatch("Beta");
  expect(mark()).toEqual({ version: 2, changed: false });
});

it("sends a change made while the last one was on its way", async () => {
  const { held, boards } = server(null);
  let answer = () => {};
  const save = boards.save.getMockImplementation()!;
  boards.save.mockImplementationOnce((write) => new Promise((resolve) => { answer = () => resolve(save(write)); }));
  await open(boards);
  click("Place Alpha");
  await wait();
  click("Place Beta");
  await wait();
  expect(boards.save).toHaveBeenCalledTimes(1);
  await act(async () => { answer(); });
  await settle();
  expect(boards.save).toHaveBeenCalledTimes(2);
  expect(held.now!.content).toMatch("Beta");
});

it("takes a newer board when nothing was changed here", async () => {
  localStorage.setItem(key, boardOf("a"));
  remember(1, false);
  await open(server(record(4, boardOf("a", "b", "c"))).boards);
  expect(cards()).toBe(3);
  expect(localStorage.getItem(key)).toBe(boardOf("a", "b", "c"));
  expect(mark()).toEqual({ version: 4, changed: false });
});

it("sends offline changes over the version they were made on", async () => {
  localStorage.setItem(key, boardOf("a", "b"));
  remember(3, true);
  const { held, boards } = server(record(3, boardOf("a")));
  await open(boards);
  expect(held.now).toMatchObject({ version: 4, content: boardOf("a", "b") });
});

it("asks when both sides changed and keeps the board that was given up", async () => {
  localStorage.setItem(key, boardOf("mine"));
  remember(1, true);
  const { held, boards } = server(record(2, boardOf("x", "y")));
  await open(boards);
  expect(state()).toBe("conflict");
  click("Place Alpha");
  await wait();
  expect(boards.save).not.toHaveBeenCalled();
  click("Use the saved one");
  await settle();
  expect(cards()).toBe(2);
  expect(localStorage.getItem(asideKey(key))).toMatch("mine");
  click("Place Alpha");
  held.now = record(9, boardOf("z"));
  await wait();
  expect(state()).toBe("conflict");
  click("Keep this one");
  await settle();
  expect(held.now).toMatchObject({ version: 10 });
  expect(held.now!.content).toMatch("Alpha");
  expect(state()).toBe("synced");
});

it("says when the app does not answer and tries again", async () => {
  localStorage.setItem(key, boardOf("a"));
  localStorage.setItem(markKey(key), "{broken");
  const { held, boards } = server(null);
  boards.load.mockImplementationOnce(offline);
  boards.save.mockImplementationOnce(offline);
  await open(boards);
  expect(state()).toBe("failed");
  click("Try again");
  await settle();
  expect(state()).toBe("failed");
  click("Try again");
  await settle();
  expect(held.now!.content).toBe(boardOf("a"));
  expect(state()).toBe("synced");
});

it("never replaces the saved board with a damaged one", async () => {
  localStorage.setItem(key, "{broken");
  remember(2, true);
  const { boards } = server(record(2, boardOf("a")));
  await open(boards);
  expect(cards()).toBe(1);
  expect(boards.save).not.toHaveBeenCalled();
});

it("does not open a saved board it cannot read", async () => {
  const { boards } = server(record(1, "{}"));
  await open(boards);
  expect(state()).toBe("failed");
  expect(cards()).toBe(0);
  click("Place Alpha");
  await wait();
  expect(boards.save).not.toHaveBeenCalled();
  expect(mark()).toEqual({ version: 0, changed: true });
});

it("forgets which version it had when the browser is full", async () => {
  remember(1, false);
  const { boards } = server(record(1, boardOf("a")));
  const write = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota"); });
  vi.spyOn(Storage.prototype, "removeItem").mockImplementationOnce(() => { throw new Error("denied"); });
  await open(boards);
  expect(cards()).toBe(1);
  click("Place Beta");
  await wait();
  expect(boards.save).toHaveBeenCalledTimes(1);
  expect(mark()).toBeNull();
  write.mockRestore();
  click("Place Alpha");
  await wait();
  expect(mark()).toEqual({ version: 3, changed: false });
});

it("works on in a full browser that already has the newest board", async () => {
  localStorage.setItem(key, boardOf("a"));
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota"); });
  await open(server(record(1, boardOf("a"))).boards);
  expect(state()).toBe("synced");
});

it("ignores answers that come after the canvas closed", async () => {
  const late: Array<() => void> = [];
  const later = <T,>(value: T | Error) => new Promise<T>((resolve, reject) => {
    late.push(() => (value instanceof Error ? reject(value) : resolve(value)));
  });
  const closed = async (boards: CanvasBoards, edit = false) => {
    const view = await open(boards);
    if (edit) {
      click("Place all 2 results");
      await wait();
    }
    view.unmount();
    await act(async () => { late.splice(0).forEach((answer) => answer()); });
    localStorage.clear();
  };
  await closed({ load: () => later(null), save: offline });
  await closed({ load: () => later<null>(new Error("late")), save: offline });
  await closed({ load: async () => null, save: () => later({ version: 1 }) }, true);
  await closed({ load: async () => null, save: () => later<{ version: number }>(new Error("late")) }, true);
  expect(late).toHaveLength(0);
});

const passage = (id: string, excerpt: string): SegmentView => ({
  ref: { document_id: "a", revision: "r", segment_id: id }, state: "current", title: "Guide", excerpt,
});

it("places a passage picked from the document of the chosen card", async () => {
  const passages = vi.fn(async () => [passage("1", "First words"), passage("2", "")]).mockImplementationOnce(offline as never);
  render(<KnowledgeCanvas graph={graph} language="en" sources={{ passages }} />);
  click("Place Alpha");
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "alp" } });
  click("Go to Alpha");
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } });
  click(/Show passages/);
  await settle();
  expect(screen.getByRole("alert").textContent).toMatch("could not be loaded");
  click(/Show passages/);
  await settle();
  expect(passages).toHaveBeenLastCalledWith("a");
  expect(screen.getByRole("button", { name: "Guide" })).toBeTruthy();
  fireEvent.change(screen.getByRole("searchbox", { name: "Find a passage" }), { target: { value: "first" } });
  expect(screen.getByText("1 of 1")).toBeTruthy();
  click("First words");
  expect(cards()).toBe(2);
  expect(screen.getByText("1 of 1")).toBeTruthy();
});

it("says when a card has no passages and ignores a late list", async () => {
  let answer = (_: SegmentView[]) => {};
  const passages = () => new Promise<SegmentView[]>((resolve) => { answer = resolve; });
  const choose = () => {
    const view = render(<KnowledgeCanvas graph={graph} language="en" sources={{ passages }} />);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "alp" } });
    if (!cards()) click("Place Alpha");
    click("Go to Alpha");
    click(/Show passages/);
    return view;
  };
  const first = choose();
  await act(async () => answer([]));
  expect(screen.getByText("This item has no passages.")).toBeTruthy();
  first.unmount();
  const second = choose();
  second.unmount();
  await act(async () => answer([]));
});

it("speaks to the app's canvas routes", async () => {
  const refs = [{ document_id: "d", revision: "r", segment_id: "s" }];
  const post = vi.spyOn(base, "post").mockImplementation((async (path: string) => (
    ok(path === "/canvas/media" ? { media: ["m"] } : { segments: ["s"] })
  )) as never);
  const get = vi.spyOn(base, "get").mockResolvedValue(ok({ segments: ["p"] }) as never);
  const put = vi.spyOn(base, "put").mockResolvedValue(ok({ version: 2 }) as never);
  expect(await canvasSources.segments(refs)).toEqual(["s"]);
  expect(await canvasSources.media(["m1"])).toEqual(["m"]);
  expect(post.mock.calls.map(([path, body]) => [path, body])).toEqual([
    ["/canvas/segments", { refs }], ["/canvas/media", { asset_ids: ["m1"] }],
  ]);
  expect(await canvasSources.passages("d")).toEqual(["p"]);
  expect(get).toHaveBeenLastCalledWith("/canvas/segments", { segments: [] }, { document_id: "d" });
  const write = { name: "n", base_version: 1, content: "c" };
  expect(await canvasBoards.save(write)).toEqual({ version: 2 });
  put.mockResolvedValue({ ok: false, status: 409, data: {}, source: "unavailable" });
  expect(await canvasBoards.save(write)).toBe("conflict");
  get.mockResolvedValue(ok(record(1, "c")) as never);
  expect(await canvasBoards.load()).toMatchObject({ version: 1 });
  get.mockResolvedValue({ ok: false, status: 404, data: {}, source: "unavailable" });
  expect(await canvasBoards.load()).toBeNull();
  get.mockResolvedValue({ ok: false, status: 500, data: {}, source: "unavailable", error: "broken" });
  await expect(canvasBoards.load()).rejects.toThrow("broken");
  render(<ConnectedCanvas graph={graph} language="en" />);
  await settle();
  expect(state()).toBe("failed");
});

it("points out cards whose sources changed, and takes over the new text only when asked", async () => {
  localStorage.setItem(key, boardOf("a", "b"));
  const copyOf = (extra: Partial<StaleCopy>): StaleCopy => ({
    workspace: "all:1", derived_kind: "canvas", derived_id: "main", derived_title: "", place: "node:a",
    source_id: "a", source_title: "Alpha", state: "changed", ...extra,
  });
  const references = [
    copyOf({}), copyOf({ place: "node:b", source_id: "b" }), copyOf({ derived_kind: "file" }),
    copyOf({ workspace: "elsewhere" }), copyOf({ place: "node:gone" }),
  ];
  vi.spyOn(referencesApi, "stale")
    .mockResolvedValueOnce(ok({ references, total: references.length, version: 7 }) as never)
    .mockImplementationOnce(() => new Promise(() => undefined))
    .mockResolvedValueOnce(ok({ references: [references[1]!], total: 1, version: 8 }) as never)
    .mockImplementation(() => new Promise(() => undefined));
  const keep = vi.spyOn(referencesApi, "keep").mockResolvedValue(ok({ kept: 1 }) as never);
  const refresh = vi.fn();
  const now = { nodes: [{ id: "a", title: "Alpha", type: "concept", summary: "new" }, { id: "b", title: "b", type: "concept" }], edges: [] };
  render(<KnowledgeCanvas graph={now} language="en" refresh={refresh} />);
  await settle();
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(screen.getByTestId("canvas-stale").textContent).toContain("The sources of 2 cards changed.");
  expect(screen.queryByRole("button", { name: "Use the new text on the card “b”" })).toBeNull();
  click("Use the new text on the card “a”");
  await settle();
  await wait();
  expect(keep).toHaveBeenCalledWith(references[0], 7);
  const saved = JSON.parse(localStorage.getItem(key)!).cards as Record<string, unknown>[];
  expect(saved.find((card) => card.nodeId === "a")).toMatchObject({ x: 0, title: "Alpha", detail: "new" });
  expect(screen.getByTestId("canvas-stale").textContent).toContain("The sources of 1 cards changed.");
  expect(refresh).toHaveBeenCalledTimes(2);
  click("Undo");
  await wait();
  expect(localStorage.getItem(key)).not.toContain("new");
});

it("goes to a card of this workspace, keeps its text, and says when that failed", async () => {
  useAppStore.setState({ workspaceId: "team" });
  localStorage.setItem(storageKey("team"), boardOf("a", "gone"));
  const copyOf = (extra: Partial<StaleCopy>): StaleCopy => ({
    workspace: "team", derived_kind: "canvas", derived_id: "main", derived_title: "", place: "node:a",
    source_id: "a", source_title: "Alpha", state: "changed", ...extra,
  });
  const references = [copyOf({}), copyOf({ place: "node:gone", source_id: "gone" }), copyOf({ workspace: "all:1" })];
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok({ references, total: 3, version: 7 }) as never)
    .mockImplementationOnce(() => new Promise(() => undefined))
    .mockResolvedValueOnce(ok({ references, total: 3, version: 7 }) as never)
    .mockImplementation(() => new Promise(() => undefined));
  const keep = vi.spyOn(referencesApi, "keep").mockResolvedValue({ ok: false, status: 409, data: { kept: 0 }, source: "unavailable" });
  render(<KnowledgeCanvas graph={graph} language="en" refresh={vi.fn()} />);
  await settle();
  const stale = screen.getByTestId("canvas-stale");
  expect(stale.textContent).toContain("The sources of 2 cards changed.");
  expect(screen.queryByRole("button", { name: "Use the new text on the card “gone”" })).toBeNull();
  const remove = () => screen.getByRole("button", { name: /^Take off / }) as HTMLButtonElement;
  expect(remove().disabled).toBe(true);
  click("Show the card “a”");
  expect(remove().disabled).toBe(false);
  click("Keep the card “a” as it is");
  await settle();
  expect(keep).toHaveBeenCalledWith(references[0], 7);
  expect(screen.getByRole("alert").textContent).toBeTruthy();
});

it("takes over a new text once when the button is pressed twice", async () => {
  localStorage.setItem(key, boardOf("a"));
  const copy: StaleCopy = { workspace: "all:1", derived_kind: "canvas", derived_id: "main", derived_title: "", place: "node:a", source_id: "a", source_title: "Alpha", state: "changed" };
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok({ references: [copy], total: 1, version: 7 }) as never).mockImplementation(() => new Promise(() => undefined));
  vi.spyOn(referencesApi, "keep").mockResolvedValue(ok({ kept: 1 }) as never);
  render(<KnowledgeCanvas graph={graph} language="en" refresh={vi.fn()} />);
  await settle();
  const button = screen.getByRole("button", { name: "Use the new text on the card “a”" });
  await act(async () => { button.click(); button.click(); });
  click("Undo");
  expect((screen.getByRole("button", { name: "Undo" }) as HTMLButtonElement).disabled).toBe(true);
});

it("has no new text ready for a card with a passage", async () => {
  const ref = { document_id: "d", revision: "r", segment_id: "s" };
  const card = makeCard({ kind: "segment", ref }, 0, 0);
  localStorage.setItem(key, new Board([card]).serialize());
  const copy: StaleCopy = { workspace: "all:1", derived_kind: "canvas", derived_id: "main", derived_title: "", place: card.id, source_id: "d", source_title: null, state: "missing" };
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok({ references: [copy], total: 1, version: 7 }) as never).mockImplementation(() => new Promise(() => undefined));
  render(<KnowledgeCanvas graph={graph} language="en" refresh={vi.fn()} />);
  await settle();
  expect(screen.getByTestId("canvas-stale").textContent).toContain("The sources of 1 cards changed.");
  expect(screen.getByRole("button", { name: /^Keep the card/ })).toBeTruthy();
  expect(screen.queryByRole("button", { name: /^Use the new text/ })).toBeNull();
});
