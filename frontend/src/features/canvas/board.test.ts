import { expect, it } from "vitest";
import { Board, BOARD_SCHEMA, cardId, linkId, makeCard, MAX_CARDS, parseBoard, type CardContent } from "./board";
import { contentOf, gridCards, linksBetween, readSourceGraph } from "./boardSources";

const node = (nodeId: string): CardContent => ({ kind: "node", nodeId, title: nodeId, detail: "" });
const everywhere = { minX: -1e9, minY: -1e9, maxX: 1e9, maxY: 1e9 };
const tie = (a: string, b: string) => ({ id: linkId(`node:${a}`, `node:${b}`), from: `node:${a}`, to: `node:${b}` });
const content = (board: Board) => {
  const { cards, links } = JSON.parse(board.serialize());
  return { cards: cards.map((card: unknown) => JSON.stringify(card)).sort(), links: links.map(String).sort() };
};
const abc = () => new Board(["a", "b", "c"].map((id, index) => makeCard(node(id), index * 1000, 0)), [tie("a", "b")]);

it("keeps cards, links and both indexes together through edits, undo and redo", () => {
  const board = abc();
  const start = content(board);
  expect(board.at(1010, 10)?.id).toBe("node:b");
  expect(board.at(500, 10)).toBeUndefined();
  board.connect("node:c", "node:b");
  board.connect("node:a", "node:a");
  board.connect("node:a", "gone");
  expect(board.links.size).toBe(2);
  board.settle(board.shift(["node:b", "gone"], 0, 5000));
  expect(board.visibleLinks({ minX: 900, minY: 2000, maxX: 1400, maxY: 6000 })).toHaveLength(2);
  board.settle(board.shift(["node:b"], 0, 0));
  board.remove(["node:b"]);
  expect([board.cards.size, board.links.size, board.visibleLinks(everywhere).length]).toEqual([2, 0, 0]);
  const end = content(board);
  board.undo();
  expect(board.at(1010, 5010)?.id).toBe("node:b");
  expect(board.links.size).toBe(2);
  board.undo();
  expect(board.at(1010, 10)?.id).toBe("node:b");
  board.undo();
  expect(content(board)).toEqual(start);
  expect([board.canUndo, board.canRedo]).toEqual([false, true]);
  board.undo();
  for (let i = 0; i < 4; i += 1) board.redo();
  expect(content(board)).toEqual(end);
  board.undo();
  board.connect("node:a", "node:b");
  expect(board.links.has(tie("a", "b").id)).toBe(false);
  expect(board.canRedo).toBe(false);
  board.remove(["gone"]);
  board.connect("node:a", "node:b");
  board.remove(["node:a"]);
  expect([board.cards.size, board.links.size]).toEqual([2, 1]);
  const loose = new Board([makeCard(node("z"), 0, 0)]);
  loose.remove(["node:z"]);
  expect(loose.bounds()).toBeNull();
});

it("rewrites only a card that it has, and only with its own content", () => {
  const board = abc();
  board.rewrite("node:gone", node("gone"));
  board.rewrite("node:a", node("b"));
  expect(board.canUndo).toBe(false);
  board.rewrite("node:a", { ...node("a"), detail: "new" } as CardContent);
  expect(board.cards.get("node:a")?.content).toMatchObject({ detail: "new" });
});

it("adds new cards only, up to the limit, and ties graph edges", () => {
  const board = abc();
  expect(board.add([makeCard(node("a"), 9, 9)])).toBe(0);
  expect(board.canUndo).toBe(false);
  expect(board.add([makeCard(node("d"), 0, 500), makeCard(node("d"), 5, 500)], [tie("d", "a"), tie("a", "d"), tie("d", "x")])).toBe(1);
  expect(board.links.size).toBe(2);
  const many = Array.from({ length: MAX_CARDS }, (_, index) => makeCard(node(`m${index}`), index, 0));
  expect(board.add(many)).toBe(MAX_CARDS - 4);
  for (let i = 0; i < 120; i += 1) board.settle(board.shift(["node:a"], 1, 0));
  let steps = 0;
  while (board.canUndo) {
    board.undo();
    steps += 1;
  }
  expect(steps).toBe(100);
});

it("round-trips every card kind with live segment references", () => {
  const ref = { document_id: "doc", revision: "r1", segment_id: "s1" };
  const contents: CardContent[] = [node("a"), { kind: "segment", ref }, { kind: "media", assetId: "m", title: "Photo" }];
  const board = new Board(contents.map((content, index) => makeCard(content, index * 10.4, 0)));
  board.connect(cardId(contents[0]!), cardId(contents[1]!));
  const copy = parseBoard(board.serialize())!;
  expect(copy.serialize()).toBe(board.serialize());
  expect([...copy.cards.values()].map((card) => card.content)).toEqual(contents);
  expect(cardId({ kind: "segment", ref: { ...ref, revision: "r2" } })).not.toBe(cardId(contents[1]!));
});

it("refuses a board it cannot trust", () => {
  const card = { x: 0, y: 0, ...node("a") };
  const text = (cards: unknown, links: unknown = [], schema = BOARD_SCHEMA) => JSON.stringify({ schema, cards, links });
  expect(parseBoard(text([{ x: 0, y: 0, kind: "node", nodeId: "a" }, { ...card, nodeId: "b", detail: "d" }], [["node:a", "node:b"]]))?.links.size).toBe(1);
  for (const bad of [
    "{",
    "[]",
    text([card], [], "other"),
    text(null),
    text([card], null),
    text(Array.from({ length: MAX_CARDS + 1 }, () => card)),
    text([null]),
    text([{ ...card, x: "0" }]),
    text([{ ...card, y: 1e9 }]),
    text([{ ...card, nodeId: "" }]),
    text([{ ...card, kind: "script" }]),
    text([{ x: 0, y: 0, kind: "segment", ref: { document_id: "d", revision: 1, segment_id: "s" } }]),
    text([{ x: 0, y: 0, kind: "media" }]),
    text([card], [["node:a", "node:a"]]),
    text([card], [["node:a", "node:z"]]),
    text([card], [7]),
  ]) expect(parseBoard(bad)).toBeNull();
});

it("reads graph nodes and edges in either envelope", () => {
  const graph = {
    nodes: [
      { id: "a", title: "Alpha", type: "concept", summary: "s" },
      { node_id: "b", type: "Image" },
      { title: "no id" },
      { id: "x".repeat(401) },
    ],
    edges: [{ from: "a", to: "b" }, { source: "a", target: "far" }, { source: "a" }],
  };
  const source = readSourceGraph({ data: graph });
  expect(source).toEqual(readSourceGraph(graph));
  expect(source.nodes.map(contentOf)).toEqual([
    { kind: "node", nodeId: "a", title: "Alpha", detail: "s" },
    { kind: "media", assetId: "b", title: "b" },
  ]);
  expect(linksBetween(source.nodes, source.edges)).toEqual([{ id: "media:b|node:a", from: "node:a", to: "media:b" }]);
  expect(readSourceGraph(null)).toEqual({ nodes: [], edges: [] });
  const cards = gridCards(source.nodes.map(contentOf), { x: 0, y: 0 });
  expect(cards[0]!.minX + cards[1]!.maxX).toBe(0);
});
