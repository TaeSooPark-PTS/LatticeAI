import type { SegmentRef } from "@/api/canvas";
import { isRecord } from "@/lib/utils";
import { RTree, type Box } from "./rtree";

export const BOARD_SCHEMA = "lattice.canvas.v1";
export const CARD_WIDTH = 220;
export const CARD_HEIGHT = 96;
export const MAX_CARDS = 20_000;
export const MAX_LINKS = 60_000;
const MAX_TEXT = 400;
const MAX_COORDINATE = 1e7;
const MAX_HISTORY = 100;

export type CardContent =
  | { kind: "node"; nodeId: string; title: string; detail: string }
  | { kind: "segment"; ref: SegmentRef }
  | { kind: "media"; assetId: string; title: string };
export type Card = Box & { id: string; content: CardContent };
export type Link = { id: string; from: string; to: string };
export type Change = { cards: { removed: Card[]; added: Card[] }; links: { removed: Link[]; added: Link[] } };
type LinkBox = Box & { link: Link };

export function cardId(content: CardContent): string {
  switch (content.kind) {
    case "node":
      return `node:${content.nodeId}`;
    case "media":
      return `media:${content.assetId}`;
    case "segment":
      return `segment:${JSON.stringify([content.ref.document_id, content.ref.revision, content.ref.segment_id])}`;
  }
}

export function makeCard(content: CardContent, x: number, y: number): Card {
  return { id: cardId(content), content, minX: x, minY: y, maxX: x + CARD_WIDTH, maxY: y + CARD_HEIGHT };
}

export const centerOf = (box: Box) => ({ x: (box.minX + box.maxX) / 2, y: (box.minY + box.maxY) / 2 });
export const linkId = (a: string, b: string) => (a < b ? `${a}|${b}` : `${b}|${a}`);

const change = (part: { removed?: Card[]; added?: Card[]; cut?: Link[]; tied?: Link[] }): Change => ({
  cards: { removed: part.removed ?? [], added: part.added ?? [] },
  links: { removed: part.cut ?? [], added: part.tied ?? [] },
});

const invert = ({ cards, links }: Change): Change => ({
  cards: { removed: cards.added, added: cards.removed },
  links: { removed: links.added, added: links.removed },
});

export class Board {
  readonly cards = new Map<string, Card>();
  readonly links = new Map<string, Link>();
  private index = new RTree<Card>();
  private linkIndex = new RTree<LinkBox>();
  private linkBoxes = new Map<string, LinkBox>();
  private attached = new Map<string, Set<string>>();
  private done: Change[] = [];
  private undone: Change[] = [];

  constructor(cards: Card[] = [], links: Link[] = []) {
    for (const card of cards) this.cards.set(card.id, card);
    this.index.load(cards);
    for (const link of links) this.register(link);
    this.linkIndex.load([...this.linkBoxes.values()]);
  }

  bounds() {
    return this.index.bounds();
  }

  visible(area: Box) {
    return this.index.search(area);
  }

  visibleLinks(area: Box) {
    return this.linkIndex.search(area);
  }

  at(x: number, y: number): Card | undefined {
    return this.index.search({ minX: x, minY: y, maxX: x, maxY: y }).at(-1);
  }

  add(cards: Card[], links: Link[] = []): number {
    const room = MAX_CARDS - this.cards.size;
    const fresh = new Map(cards.filter((card) => !this.cards.has(card.id)).map((card) => [card.id, card]));
    const added = [...fresh.values()].slice(0, room);
    const known = new Set([...this.cards.keys(), ...added.map((card) => card.id)]);
    const tied = this.usable(links, (id) => known.has(id));
    if (added.length || tied.length) this.commit(change({ added, tied }));
    return added.length;
  }

  connect(from: string, to: string) {
    const existing = this.links.get(linkId(from, to));
    if (existing) {
      this.commit(change({ cut: [existing] }));
      return;
    }
    const tied = this.usable([{ id: linkId(from, to), from, to }], (id) => this.cards.has(id));
    if (tied.length) this.commit(change({ tied }));
  }

  remove(ids: Iterable<string>) {
    const removed = this.pick(ids);
    const cut = new Set(removed.flatMap((card) => [...this.attached.get(card.id) ?? []]));
    if (removed.length) this.commit(change({ removed, cut: [...cut].map((id) => this.links.get(id)!) }));
  }

  rewrite(id: string, content: CardContent) {
    const card = this.cards.get(id);
    if (card && cardId(content) === id) this.commit(change({ removed: [card], added: [{ ...card, content }] }));
  }

  shift(ids: Iterable<string>, dx: number, dy: number): Card[] {
    const removed = this.pick(ids);
    this.apply(change({
      removed,
      added: removed.map((card) => ({
        ...card,
        minX: card.minX + dx,
        minY: card.minY + dy,
        maxX: card.maxX + dx,
        maxY: card.maxY + dy,
      })),
    }));
    return removed;
  }

  settle(before: Card[]) {
    const added = before.map((card) => this.cards.get(card.id)!);
    if (added.some((card, index) => card.minX !== before[index]!.minX || card.minY !== before[index]!.minY)) {
      this.record(change({ removed: before, added }));
    }
  }

  get canUndo() {
    return this.done.length > 0;
  }

  get canRedo() {
    return this.undone.length > 0;
  }

  undo() {
    const last = this.done.pop();
    if (!last) return;
    this.apply(invert(last));
    this.undone.push(last);
  }

  redo() {
    const next = this.undone.pop();
    if (!next) return;
    this.apply(next);
    this.done.push(next);
  }

  serialize(): string {
    return JSON.stringify({
      schema: BOARD_SCHEMA,
      cards: [...this.cards.values()].map((card) => ({ x: Math.round(card.minX), y: Math.round(card.minY), ...card.content })),
      links: [...this.links.values()].map(({ from, to }) => [from, to]),
    });
  }

  private pick(ids: Iterable<string>): Card[] {
    return [...ids].flatMap((id) => this.cards.get(id) ?? []);
  }

  private usable(links: Link[], known: (id: string) => boolean): Link[] {
    const fresh = new Map<string, Link>();
    for (const link of links) {
      if (link.from !== link.to && known(link.from) && known(link.to) && !this.links.has(link.id)) fresh.set(link.id, link);
    }
    return [...fresh.values()].slice(0, MAX_LINKS - this.links.size);
  }

  private commit(next: Change) {
    this.apply(next);
    this.record(next);
  }

  private record(next: Change) {
    this.done.push(next);
    if (this.done.length > MAX_HISTORY) this.done.shift();
    this.undone = [];
  }

  private apply({ cards, links }: Change) {
    for (const link of links.removed) this.unregister(link);
    const moved = new Set<string>();
    for (const card of cards.removed) {
      this.index.remove(this.cards.get(card.id)!);
      this.cards.delete(card.id);
    }
    for (const card of cards.added) {
      this.cards.set(card.id, card);
      this.index.insert(card);
      this.attached.get(card.id)?.forEach((id) => moved.add(id));
    }
    for (const id of moved) {
      const link = this.links.get(id)!;
      this.unregister(link);
      this.linkIndex.insert(this.register(link));
    }
    for (const link of links.added) this.linkIndex.insert(this.register(link));
  }

  private register(link: Link): LinkBox {
    const a = centerOf(this.cards.get(link.from)!);
    const b = centerOf(this.cards.get(link.to)!);
    const box = {
      link,
      minX: Math.min(a.x, b.x),
      minY: Math.min(a.y, b.y),
      maxX: Math.max(a.x, b.x),
      maxY: Math.max(a.y, b.y),
    };
    this.links.set(link.id, link);
    this.linkBoxes.set(link.id, box);
    for (const id of [link.from, link.to]) {
      const ids = this.attached.get(id);
      if (ids) ids.add(link.id);
      else this.attached.set(id, new Set([link.id]));
    }
    return box;
  }

  private unregister(link: Link) {
    this.linkIndex.remove(this.linkBoxes.get(link.id)!);
    this.linkBoxes.delete(link.id);
    this.links.delete(link.id);
    this.attached.get(link.from)!.delete(link.id);
    this.attached.get(link.to)!.delete(link.id);
  }
}

const isText = (value: unknown): value is string => typeof value === "string" && value.length > 0 && value.length <= MAX_TEXT;
const isPlace = (value: unknown): value is number => typeof value === "number" && Math.abs(value) <= MAX_COORDINATE;

export function isSegmentRef(value: unknown): value is SegmentRef {
  return isRecord(value) && isText(value.document_id) && isText(value.revision) && isText(value.segment_id);
}

function readContent(raw: Record<string, unknown>): CardContent | null {
  if (raw.kind === "segment" && isSegmentRef(raw.ref)) {
    const { document_id, revision, segment_id } = raw.ref;
    return { kind: "segment", ref: { document_id, revision, segment_id } };
  }
  const title = isText(raw.title) ? raw.title : "";
  if (raw.kind === "node" && isText(raw.nodeId)) {
    return { kind: "node", nodeId: raw.nodeId, title, detail: isText(raw.detail) ? raw.detail : "" };
  }
  return raw.kind === "media" && isText(raw.assetId) ? { kind: "media", assetId: raw.assetId, title } : null;
}

export function parseBoard(text: string): Board | null {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return null;
  }
  if (!isRecord(data) || data.schema !== BOARD_SCHEMA || !Array.isArray(data.cards) || !Array.isArray(data.links)) return null;
  if (data.cards.length > MAX_CARDS || data.links.length > MAX_LINKS) return null;
  const cards = new Map<string, Card>();
  for (const raw of data.cards) {
    const content = isRecord(raw) && isPlace(raw.x) && isPlace(raw.y) ? readContent(raw) : null;
    if (!content) return null;
    const card = makeCard(content, raw.x, raw.y);
    cards.set(card.id, card);
  }
  const links = new Map<string, Link>();
  for (const raw of data.links) {
    const [from, to] = Array.isArray(raw) ? raw : [];
    if (from === to || !cards.has(from) || !cards.has(to)) return null;
    links.set(linkId(from, to), { id: linkId(from, to), from, to });
  }
  return new Board([...cards.values()], [...links.values()]);
}
