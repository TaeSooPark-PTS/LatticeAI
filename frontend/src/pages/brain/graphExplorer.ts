import type { ElementDefinition } from "cytoscape";
import { isSupersededNode } from "@/features/brain3d/brainGrowth";
import { t, type Language } from "@/i18n";
import { asArray, isRecord as isRecordValue, plainText, shortId } from "@/lib/utils";

export type LabelMode = "important" | "all" | "off";

export type GraphNode = {
  id: string;
  label: string;
  type: string;
  group: string;
  summary: string;
  source: string;
  importance: number;
  degree: number;
  status?: string;
  updatedAt?: string;
  searchText: string;
  raw: Record<string, unknown>;
  position?: ElementDefinition["position"];
};

export type GraphEdge = {
  id: string;
  source: string;
  target: string;
  label: string;
  weight: number;
  superseded?: boolean;
};

export type GraphGroup = {
  id: string;
  label: string;
  color: string;
  count: number;
  visibleCount: number;
  collapsed: boolean;
};

export type ParsedGraph = {
  nodes: GraphNode[];
  edges: GraphEdge[];
  groups: GraphGroup[];
  conflictNodeIds?: Set<string>;
};

const CONFLICT_RELATIONS = new Set([
  "CONTRADICTS",
  "CONFLICTS_WITH",
  "REFUTES",
  "DISPUTES",
  "SUPERSEDES",
  "REPLACES",
]);

export function isConflictRelation(label: string): boolean {
  return CONFLICT_RELATIONS.has(label.trim().toUpperCase());
}

export type ExplorerModel = ParsedGraph & {
  elements: ElementDefinition[];
  visibleNodes: GraphNode[];
  visibleEdges: GraphEdge[];
  totalNodes: number;
  totalEdges: number;
  hiddenByFilters: number;
};

const groupDefinitions = [
  { id: "knowledge", labelKey: "brain.group.knowledge", token: "--knowledge", fallback: "205 55% 66%", types: ["topic", "concept", "entity", "decision", "insight", "claim", "fact"] },
  { id: "source", labelKey: "brain.group.source", token: "--library", fallback: "195 45% 62%", types: ["file", "document", "source", "chunk", "note", "url", "page", "image", "transcript"] },
  { id: "activity", labelKey: "brain.group.activity", token: "--act", fallback: "30 66% 62%", types: ["task", "workflow", "agent", "run", "approval", "hook"] },
  { id: "memory", labelKey: "brain.group.memory", token: "--memory", fallback: "168 48% 58%", types: ["memory", "conversation", "message", "chat", "context"] },
  { id: "people", labelKey: "brain.group.people", token: "--connection", fallback: "278 44% 72%", types: ["person", "user", "team", "organization", "org"] },
  { id: "system", labelKey: "brain.group.system", token: "--fg-muted", fallback: "46 8% 66%", types: ["model", "skill", "plugin", "setting", "policy", "device", "storage"] },
  { id: "other", labelKey: "brain.group.other", token: "--fg", fallback: "43 26% 94%", types: [] },
] as const;

const CYTOSCAPE_HSL = /^(-?[\d.]+)[\s,]+([\d.]+)%[\s,]+([\d.]+)%$/;
const LAST_RESORT_COLOR = "hsl(205, 55%, 66%)";

function asCytoscapeColor(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const unwrapped = /^hsla?\(\s*(.+?)\s*\)$/i.exec(trimmed)?.[1] ?? trimmed;
  const triple = CYTOSCAPE_HSL.exec(unwrapped);
  if (triple) return `hsl(${triple[1]}, ${triple[2]}%, ${triple[3]}%)`;
  if (/^#(?:[0-9a-f]{3}|[0-9a-f]{6})$/i.test(trimmed) || /^rgba?\(/i.test(trimmed)) return trimmed;
  return null;
}

export function resolveTokenColor(token: string, fallback: string): string {
  const raw = getComputedStyle(document.documentElement).getPropertyValue(token).trim();
  return asCytoscapeColor(raw) ?? asCytoscapeColor(fallback) ?? LAST_RESORT_COLOR;
}

type Channels = [number, number, number];

function channels(color: string): Channels | null {
  const hex = /^#([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(color)?.[1];
  if (hex) {
    const size = hex.length / 3;
    const pair = (at: number) => parseInt(hex.slice(at * size, (at + 1) * size).repeat(3 - size), 16);
    return [pair(0), pair(1), pair(2)];
  }
  const [first, second, third, ...rest] = (color.match(/-?[\d.]+/g) ?? []).map(Number);
  if (first === undefined || second === undefined || third === undefined || rest.length) return null;
  if (color.startsWith("rgb")) return [first, second, third];
  const light = third / 100;
  const reach = (second / 100) * Math.min(light, 1 - light);
  const channel = (offset: number) => {
    const turn = (((offset + first / 30) % 12) + 12) % 12;
    return 255 * (light - reach * Math.max(-1, Math.min(turn - 3, 9 - turn, 1)));
  };
  return [channel(0), channel(8), channel(4)];
}

export function drawnOver(top: string, under: string, opacity: number): string {
  const [above, below] = [channels(top), channels(under)];
  if (!above || !below) return top;
  const mix = (at: 0 | 1 | 2) => Math.round(above[at] * opacity + below[at] * (1 - opacity));
  return `rgb(${mix(0)}, ${mix(1)}, ${mix(2)})`;
}

export function graphGroupColor(groupId: string): string {
  const definition = groupDefinition(groupId);
  return resolveTokenColor(definition.token, definition.fallback);
}

export function graphInkColor(): string {
  return resolveTokenColor("--fg", "43 26% 94%");
}

const groupLookup: Map<string, string> = new Map(groupDefinitions.flatMap((group) => group.types.map((type) => [type, group.id])));

export const isRecord = isRecordValue;

function field(record: Record<string, unknown>, keys: string[], fallback = "") {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value;
    if (typeof value === "number" && Number.isFinite(value)) return String(value);
  }
  return fallback;
}

function numberField(record: Record<string, unknown>, keys: string[]) {
  for (const key of keys) {
    const value = Number(record[key]);
    if (Number.isFinite(value)) return value;
  }
  return 0;
}

function nestedRecord(record: Record<string, unknown>, key: string) {
  return isRecord(record[key]) ? record[key] as Record<string, unknown> : {};
}

function groupForType(type: string) {
  return groupLookup.get(type.toLowerCase()) || "other";
}

function groupDefinition(id: string) {
  return groupDefinitions.find((group) => group.id === id) || groupDefinitions[groupDefinitions.length - 1]!;
}

export function parseGraph(data: unknown, language: Language = "en"): ParsedGraph & { conflictNodeIds: Set<string> } {
  let graph = isRecord(data) ? data : {};
  if (isRecord(graph.data) && (Array.isArray(graph.data.nodes) || isRecord(graph.data.nodes))) {
    graph = graph.data as Record<string, unknown>;
  }
  const rawNodes = asArray<Record<string, unknown>>(graph.nodes);
  const rawEdges = asArray<Record<string, unknown>>(graph.edges);
  const ids = new Set(rawNodes.map((node) => field(node, ["id", "node_id", "title", "label"])).filter(Boolean));
  const edges = rawEdges.flatMap((edge, index): GraphEdge[] => {
    const source = field(edge, ["from", "source", "source_id"]);
    const target = field(edge, ["to", "target", "target_id"]);
    if (!source || !target || !ids.has(source) || !ids.has(target)) return [];
    return [{
      id: field(edge, ["id"], `edge-${index}`),
      source,
      target,
      label: field(edge, ["type", "label", "relationship"], "related"),
      superseded: edge.superseded === true,
      weight: Math.max(0.2, numberField(edge, ["weight", "score", "confidence"]) || 1),
    }];
  });
  const degree = new Map<string, number>();
  edges.forEach((edge) => {
    degree.set(edge.source, (degree.get(edge.source) || 0) + 1);
    degree.set(edge.target, (degree.get(edge.target) || 0) + 1);
  });
  const maxDegree = Math.max(1, ...Array.from(degree.values()));
  const nodes = rawNodes.flatMap((node): GraphNode[] => {
    const id = field(node, ["id", "node_id", "title", "label"]);
    if (!id) return [];
    const metadata = nestedRecord(node, "metadata");
    const metrics = nestedRecord(metadata, "graph_metrics");
    const type = field(node, ["type", "kind", "category"], "Node");
    const label = plainText(field(node, ["title", "label", "name"], "")) || shortId(id, 38);
    const explicitImportance = numberField(node, ["importance_norm", "importance", "score"]) || numberField(metrics, ["importance_norm", "importance", "centrality"]);
    const nodeDegree = degree.get(id) || 0;
    const importance = Math.max(0.08, Math.min(1, explicitImportance || (nodeDegree / maxDegree) * 0.8 + 0.12));
    const summary = plainText(field(node, ["summary", "description", "snippet"]))
      || plainText(field(metadata, ["summary", "description", "relative_path", "filename"]));
    const source = field(node, ["source", "path"]) || field(metadata, ["source", "relative_path", "filename"]);
    const status = field(node, ["status"]) || field(metadata, ["lifecycle_status", "status"]) || (field(metadata, ["superseded_by"]) ? "superseded" : "active");
    const updatedAt = field(node, ["updated_at", "created_at"]) || field(metadata, ["updated_at", "created_at", "captured_at"]);
    const searchText = [id, label, type, summary, source, Object.keys(metadata).join(" ")].join(" ").toLowerCase();
    const { x, y } = nestedRecord(node, "position");
    const position = typeof x === "number" && typeof y === "number" && Number.isFinite(x) && Number.isFinite(y) ? { x, y } : undefined;
    return [{ position, id, label, type, group: groupForType(type), summary, source, importance, degree: nodeDegree, status, updatedAt, searchText, raw: node }];
  });
  const conflictNodeIds = new Set<string>();
  edges.forEach((edge) => {
    if (isConflictRelation(edge.label)) {
      conflictNodeIds.add(edge.source);
      conflictNodeIds.add(edge.target);
    }
  });
  const groupCounts = new Map<string, number>();
  nodes.forEach((node) => groupCounts.set(node.group, (groupCounts.get(node.group) || 0) + 1));
  const groups = groupDefinitions.map((group) => ({
    id: group.id,
    label: t(language, group.labelKey),
    color: graphGroupColor(group.id),
    count: groupCounts.get(group.id) || 0,
    visibleCount: 0,
    collapsed: false,
  })).filter((group) => group.count > 0);
  return { nodes, edges, groups, conflictNodeIds };
}

export function buildExplorerModel({
  graph,
  search,
  groupFilter,
  minImportance,
  collapsedGroups,
  selectedId,
  labelMode,
  maxNodes,
  conflictsOnly = false,
  showSuperseded = true,
}: {
  graph: ParsedGraph;
  search: string;
  groupFilter: string;
  minImportance: number;
  collapsedGroups: Set<string>;
  selectedId: string | null;
  labelMode: LabelMode;
  maxNodes: number;
  conflictsOnly?: boolean;
  showSuperseded?: boolean;
}): ExplorerModel {
  const query = search.trim().toLowerCase();
  const neighborIds = new Set<string>();
  if (selectedId && !selectedId.startsWith("group:")) {
    neighborIds.add(selectedId);
    graph.edges.forEach((edge) => {
      if (edge.source === selectedId) neighborIds.add(edge.target);
      if (edge.target === selectedId) neighborIds.add(edge.source);
    });
  }
  const current = showSuperseded ? graph.nodes : graph.nodes.filter((node) => !isSupersededNode(node));
  const filtered = current
    .filter((node) => !conflictsOnly || Boolean(graph.conflictNodeIds?.has(node.id)))
    .filter((node) => groupFilter === "all" || node.group === groupFilter || node.type === groupFilter)
    .filter((node) => query ? node.searchText.includes(query) : node.importance >= minImportance)
    .filter((node) => !neighborIds.size || neighborIds.has(node.id))
    .sort((a, b) => (b.importance + b.degree / 25) - (a.importance + a.degree / 25));
  const capped = filtered.slice(0, maxNodes);
  const visibleCandidateIds = new Set(capped.map((node) => node.id));
  const ink = graphInkColor();
  const groupPositions = new Map<string, { x: number; y: number; count: number }>();
  const allPositioned = graph.nodes.every((node) => node.position !== undefined);
  for (const node of graph.nodes) {
    if (!node.position) continue;
    const sum = groupPositions.get(node.group) ?? { x: 0, y: 0, count: 0 };
    sum.x += node.position.x;
    sum.y += node.position.y;
    sum.count += 1;
    groupPositions.set(node.group, sum);
  }
  const aggregateNodes = new Map<string, { id: string; group: GraphGroup; count: number; maxImportance: number }>();
  const visibleNodes = capped.filter((node) => {
    if (!collapsedGroups.has(node.group)) return true;
    const definition = groupDefinition(node.group);
    const group = graph.groups.find((item) => item.id === node.group);
    const aggregateId = `group:${node.group}`;
    const current = aggregateNodes.get(aggregateId);
    aggregateNodes.set(aggregateId, {
      id: aggregateId,
      group: { id: definition.id, label: group?.label || definition.id, color: group?.color ?? graphGroupColor(definition.id), count: 0, visibleCount: 0, collapsed: true },
      count: (current?.count || 0) + 1,
      maxImportance: Math.max(current?.maxImportance || 0, node.importance),
    });
    return false;
  });
  const visibleNodeIds = new Set(visibleNodes.map((node) => node.id));
  const aggregateIds = new Set(aggregateNodes.keys());
  const visibleEdges = graph.edges.filter((edge) =>
    (showSuperseded || !edge.superseded) && visibleCandidateIds.has(edge.source) && visibleCandidateIds.has(edge.target),
  );
  const nodesById = new Map(graph.nodes.slice().reverse().map((node) => [node.id, node]));
  const mappedEdges = visibleEdges.flatMap((edge, index): ElementDefinition[] => {
    const sourceNode = nodesById.get(edge.source);
    const targetNode = nodesById.get(edge.target);
    const source = visibleNodeIds.has(edge.source) ? edge.source : sourceNode && aggregateIds.has(`group:${sourceNode.group}`) ? `group:${sourceNode.group}` : "";
    const target = visibleNodeIds.has(edge.target) ? edge.target : targetNode && aggregateIds.has(`group:${targetNode.group}`) ? `group:${targetNode.group}` : "";
    if (!source || !target || source === target) return [];
    return [{
      data: {
        id: `${edge.id}-${index}-${source}-${target}`,
        source,
        target,
        label: edge.label,
        width: Math.max(1, Math.min(4, edge.weight)),
      },
      classes: selectedId && (edge.source === selectedId || edge.target === selectedId) ? "connected" : "",
    }];
  });
  const nodeElements: ElementDefinition[] = visibleNodes.map((node) => {
    const definition = groupDefinition(node.group);
    const group = graph.groups.find((item) => item.id === node.group);
    const matched = query && node.searchText.includes(query);
    const label = labelMode === "off" ? "" : labelMode === "all" || node.importance > 0.55 || node.degree > 1 || matched || selectedId === node.id ? node.label : "";
    return {
      position: node.position,
      data: {
        groupId: node.group,
        id: node.id,
        label: node.label,
        displayLabel: label,
        type: node.type,
        group: group?.label || definition.id,
        color: group?.color ?? graphGroupColor(definition.id),
        borderColor: selectedId === node.id ? ink : group?.color ?? graphGroupColor(definition.id),
        size: Math.round(20 + node.importance * 34 + Math.min(node.degree, 10) * 2),
      },
      classes: [
        selectedId === node.id ? "selected" : "",
        matched ? "match" : "",
      ].filter(Boolean).join(" "),
    };
  });
  const aggregateElements: ElementDefinition[] = Array.from(aggregateNodes.values()).map((aggregate) => {
    const sum = groupPositions.get(aggregate.group.id);
    return {
    position: allPositioned && sum ? { x: sum.x / sum.count, y: sum.y / sum.count } : undefined,
    data: {
      groupId: aggregate.group.id,
      id: aggregate.id,
      label: aggregate.group.label,
      displayLabel: `${aggregate.group.label} (${aggregate.count})`,
      type: "Cluster",
      group: aggregate.group.label,
      color: aggregate.group.color,
      borderColor: ink,
      size: Math.round(34 + Math.min(aggregate.count, 28) * 2 + aggregate.maxImportance * 16),
    },
    classes: "cluster",
  };
  });
  const visibleCounts = new Map<string, number>();
  visibleNodes.forEach((node) => visibleCounts.set(node.group, (visibleCounts.get(node.group) || 0) + 1));
  const currentCounts = new Map<string, number>();
  current.forEach((node) => currentCounts.set(node.group, (currentCounts.get(node.group) || 0) + 1));
  const groups = graph.groups.map((group) => ({
    ...group,
    count: currentCounts.get(group.id) || 0,
    visibleCount: (visibleCounts.get(group.id) || 0) + (aggregateNodes.get(`group:${group.id}`)?.count || 0),
    collapsed: collapsedGroups.has(group.id),
  }));
  return {
    ...graph,
    groups,
    elements: [...aggregateElements, ...nodeElements, ...mappedEdges],
    visibleNodes,
    visibleEdges,
    totalNodes: graph.nodes.length,
    totalEdges: graph.edges.length,
    hiddenByFilters: Math.max(0, graph.nodes.length - capped.length),
  };
}

export function nodeDisplayLabels(model: Pick<ExplorerModel, "elements">): Map<string, string> {
  const labels = new Map<string, string>();
  for (const element of model.elements) {
    const { id, displayLabel } = element.data;
    if (id && typeof displayLabel === "string" && displayLabel) labels.set(id, displayLabel);
  }
  return labels;
}
