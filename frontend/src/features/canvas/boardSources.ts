import { asArray, isRecord } from "@/lib/utils";
import { linkId, makeCard, cardId, CARD_HEIGHT, CARD_WIDTH, type Card, type CardContent, type Link } from "./board";

export type SourceNode = { id: string; label: string; type: string; summary: string };
export type SourceEdge = { source: string; target: string };

const MEDIA_TYPES = new Set(["image", "photo", "video", "audio"]);
const GAP = 28;
const TEXT_LIMIT = 400;

export function contentOf(node: SourceNode): CardContent {
  const title = node.label.slice(0, TEXT_LIMIT);
  if (MEDIA_TYPES.has(node.type.toLowerCase())) return { kind: "media", assetId: node.id, title };
  return { kind: "node", nodeId: node.id, title, detail: node.summary.slice(0, TEXT_LIMIT) };
}

export function readSourceGraph(data: unknown): { nodes: SourceNode[]; edges: SourceEdge[] } {
  const outer = isRecord(data) ? data : {};
  const graph = isRecord(outer.data) ? outer.data : outer;
  const text = (...values: unknown[]) => String(values.find((value) => typeof value === "string" && value.trim()) ?? "");
  return {
    nodes: asArray<Record<string, unknown>>(graph.nodes).flatMap((node) => {
      const id = text(node.id, node.node_id);
      return id && id.length <= TEXT_LIMIT
        ? [{ id, label: text(node.title, node.label, node.name) || id, type: text(node.type), summary: text(node.summary) }]
        : [];
    }),
    edges: asArray<Record<string, unknown>>(graph.edges).flatMap((edge) => {
      const source = text(edge.from, edge.source, edge.source_id);
      const target = text(edge.to, edge.target, edge.target_id);
      return source && target ? [{ source, target }] : [];
    }),
  };
}

export function gridCards(contents: CardContent[], center: { x: number; y: number }): Card[] {
  const columns = Math.ceil(Math.sqrt(contents.length));
  const rows = Math.ceil(contents.length / columns);
  const left = center.x - (columns * (CARD_WIDTH + GAP) - GAP) / 2;
  const top = center.y - (rows * (CARD_HEIGHT + GAP) - GAP) / 2;
  return contents.map((content, index) => makeCard(
    content,
    Math.round(left + (index % columns) * (CARD_WIDTH + GAP)),
    Math.round(top + Math.floor(index / columns) * (CARD_HEIGHT + GAP)),
  ));
}

export function linksBetween(nodes: SourceNode[], edges: SourceEdge[]): Link[] {
  const ids = new Map(nodes.map((node) => [node.id, cardId(contentOf(node))]));
  return edges.flatMap(({ source, target }) => {
    const from = ids.get(source);
    const to = ids.get(target);
    return from && to ? [{ id: linkId(from, to), from, to }] : [];
  });
}
