import type { MediaView, SegmentView } from "@/api/canvas";
import { centerOf, type Board, type Card } from "./board";
import type { Box } from "./rtree";

export type Camera = { x: number; y: number; scale: number };
export type CardViews = {
  segments: ReadonlyMap<string, SegmentView>;
  media: ReadonlyMap<string, MediaView & { image: CanvasImageSource | null }>;
};
export type CanvasPalette = {
  card: string;
  ink: string;
  muted: string;
  border: string;
  selected: string;
  link: string;
  kinds: Record<Card["content"]["kind"], string>;
};
export type CanvasCopy = Record<Card["content"]["kind"] | SegmentView["state"] | "pending", string>;
export type Scene = {
  board: Board;
  camera: Camera;
  width: number;
  height: number;
  ratio: number;
  selection: ReadonlySet<string>;
  views: CardViews;
  palette: CanvasPalette;
  copy: CanvasCopy;
};
export type DrawStats = { cards: number; links: number; detail: "block" | "title" | "full" };

const TITLE_SCALE = 0.3;
const FULL_SCALE = 0.6;
const PADDING = 12;
const STRIPE = 5;
const FONT = "system-ui, sans-serif";
const KINDS = ["node", "segment", "media"] as const;

export function viewportOf({ camera, width, height }: Pick<Scene, "camera" | "width" | "height">): Box {
  return {
    minX: -camera.x / camera.scale,
    minY: -camera.y / camera.scale,
    maxX: (width - camera.x) / camera.scale,
    maxY: (height - camera.y) / camera.scale,
  };
}

export function readCanvasPalette(): CanvasPalette {
  const styles = getComputedStyle(document.documentElement);
  const color = (token: string) => `hsl(${styles.getPropertyValue(token).trim()})`;
  return {
    card: color("--surface-raised"),
    ink: color("--fg"),
    muted: color("--fg-muted"),
    border: color("--border"),
    selected: color("--primary"),
    link: color("--fg-muted"),
    kinds: { node: color("--knowledge"), segment: color("--library"), media: color("--memory") },
  };
}

const clipped = new Map<string, string>();
const CLIP_CACHE = 5000;

export function clipText(context: CanvasRenderingContext2D, text: string, width: number): string {
  const key = `${context.font}|${width}|${text}`;
  const known = clipped.get(key);
  if (known !== undefined) return known;
  let result = text;
  if (context.measureText(text).width > width) {
    const characters = Array.from(text);
    let low = 0;
    let high = characters.length;
    while (low < high) {
      const middle = Math.ceil((low + high) / 2);
      if (context.measureText(`${characters.slice(0, middle).join("")}…`).width <= width) low = middle;
      else high = middle - 1;
    }
    result = `${characters.slice(0, low).join("")}…`;
  }
  if (clipped.size >= CLIP_CACHE) clipped.clear();
  clipped.set(key, result);
  return result;
}

export function describeCard(card: Card, views: CardViews, copy: CanvasCopy) {
  const { content } = card;
  if (content.kind === "segment") {
    const view = views.segments.get(card.id);
    const { document_id, revision, segment_id } = content.ref;
    const reference = `${document_id} @ ${revision} # ${segment_id}`;
    return {
      label: `${copy.segment} · ${copy[view?.state ?? "pending"]}`,
      title: view?.title || reference,
      detail: view?.excerpt || reference,
    };
  }
  if (content.kind === "media") {
    const type = views.media.get(card.id)?.media_type ?? "";
    return { label: copy.media, title: content.title || content.assetId, detail: type };
  }
  return { label: copy.node, title: content.title || content.nodeId, detail: content.detail };
}

export function drawBoard(context: CanvasRenderingContext2D, scene: Scene): DrawStats {
  const { board, camera, palette, ratio, selection, views } = scene;
  const { scale } = camera;
  const area = viewportOf(scene);
  context.setTransform(1, 0, 0, 1, 0, 0);
  context.clearRect(0, 0, scene.width * ratio, scene.height * ratio);
  context.setTransform(scale * ratio, 0, 0, scale * ratio, camera.x * ratio, camera.y * ratio);

  const links = board.visibleLinks(area);
  if (links.length) {
    context.beginPath();
    for (const { link } of links) {
      const from = centerOf(board.cards.get(link.from)!);
      const to = centerOf(board.cards.get(link.to)!);
      context.moveTo(from.x, from.y);
      context.lineTo(to.x, to.y);
    }
    context.strokeStyle = palette.link;
    context.globalAlpha = 0.45;
    context.lineWidth = 1 / scale;
    context.stroke();
    context.globalAlpha = 1;
  }

  const cards = board.visible(area);
  const detail = scale >= FULL_SCALE ? "full" : scale >= TITLE_SCALE ? "title" : "block";
  if (detail === "block") {
    for (const kind of KINDS) {
      context.fillStyle = palette.kinds[kind];
      for (const card of cards) {
        if (card.content.kind === kind) context.fillRect(card.minX, card.minY, card.maxX - card.minX, card.maxY - card.minY);
      }
    }
  } else {
    drawFaces(context, cards, scene);
    drawText(context, cards, scene, detail === "full");
  }

  context.strokeStyle = palette.selected;
  context.lineWidth = 3 / scale;
  for (const card of cards) {
    if (selection.has(card.id)) context.strokeRect(card.minX, card.minY, card.maxX - card.minX, card.maxY - card.minY);
  }
  if (detail === "full") {
    for (const card of cards) {
      const image = views.media.get(card.id)?.image;
      if (image) context.drawImage(image, card.maxX - 76, card.minY + PADDING, 64, 64);
    }
  }
  return { cards: cards.length, links: links.length, detail };
}

function drawFaces(context: CanvasRenderingContext2D, cards: Card[], { camera, palette }: Scene) {
  context.fillStyle = palette.card;
  context.strokeStyle = palette.border;
  context.lineWidth = 1 / camera.scale;
  for (const card of cards) {
    context.fillRect(card.minX, card.minY, card.maxX - card.minX, card.maxY - card.minY);
    context.strokeRect(card.minX, card.minY, card.maxX - card.minX, card.maxY - card.minY);
  }
  for (const kind of KINDS) {
    context.fillStyle = palette.kinds[kind];
    for (const card of cards) {
      if (card.content.kind === kind) context.fillRect(card.minX, card.minY, STRIPE, card.maxY - card.minY);
    }
  }
}

function drawText(context: CanvasRenderingContext2D, cards: Card[], { palette, views, copy }: Scene, full: boolean) {
  const lines = cards.map((card) => {
    const inset = views.media.get(card.id)?.image ? 72 : 0;
    return { card, width: card.maxX - card.minX - STRIPE - PADDING * 2 - inset, ...describeCard(card, views, copy) };
  });
  const write = (font: string, color: string, top: number, pick: (line: (typeof lines)[number]) => string) => {
    context.font = font;
    context.fillStyle = color;
    for (const line of lines) {
      context.fillText(clipText(context, pick(line), line.width), line.card.minX + STRIPE + PADDING, line.card.minY + top);
    }
  };
  context.textBaseline = "alphabetic";
  write(`600 15px ${FONT}`, palette.ink, 50, (line) => line.title);
  if (!full) return;
  write(`11px ${FONT}`, palette.muted, 26, (line) => line.label);
  write(`12px ${FONT}`, palette.muted, 74, (line) => line.detail);
}
