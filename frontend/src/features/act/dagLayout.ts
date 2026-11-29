import type { Edge, Node } from "reactflow";

export type DagWorkflowNode = {
  id: string;
  type?: string;
  name?: string;
  next?: string | null;
  config?: Record<string, unknown>;
  branches?: string[];
  status?: string;
};

export type DagNodeData = {
  label: string;
  nodeType: string;
  status: string;
  next: string | null;
  config: Record<string, unknown>;
};

export type DagLayoutResult = {
  nodes: Array<Node<DagNodeData>>;
  edges: Edge[];
  layers: string[][];
};

const NODE_X_SPACING = 240;
const NODE_Y_SPACING = 115;

export function collectOutgoingTargets(node: DagWorkflowNode): string[] {
  const targets: string[] = [];
  if (typeof node.next === "string" && node.next.trim()) {
    targets.push(node.next.trim());
  }
  if (Array.isArray(node.branches)) {
    for (const target of node.branches) {
      if (typeof target === "string" && target.trim() && !targets.includes(target.trim())) {
        targets.push(target.trim());
      }
    }
  }
  return targets;
}

export function computeDagLayout(
  rawNodes: DagWorkflowNode[],
  stepStatuses: Record<string, string> = {},
): DagLayoutResult {
  const byId = new Map<string, DagWorkflowNode>();
  const order: string[] = [];
  for (let i = 0; i < rawNodes.length; i += 1) {
    const item = rawNodes[i]!;
    const id = (item.id || `step-${i + 1}`).trim();
    if (!byId.has(id)) {
      byId.set(id, { ...item, id });
      order.push(id);
    }
  }

  const adj = new Map<string, string[]>();
  const indegree = new Map<string, number>();
  for (const id of order) {
    adj.set(id, []);
    indegree.set(id, 0);
  }
  for (const id of order) {
    const targets = collectOutgoingTargets(byId.get(id)!).filter((t) => byId.has(t) && t !== id);
    adj.set(id, targets);
    for (const t of targets) {
      indegree.set(t, (indegree.get(t) || 0) + 1);
    }
  }

  const rank = new Map<string, number>();
  const queue = order.filter((id) => (indegree.get(id) || 0) === 0);
  const visited = new Set<string>();
  while (queue.length > 0) {
    const cur = queue.shift()!;
    visited.add(cur);
    const curRank = rank.get(cur) || 0;
    for (const next of adj.get(cur)!) {
      const candidate = curRank + 1;
      if (candidate > (rank.get(next) || 0)) {
        rank.set(next, candidate);
      }
      const nextIn = indegree.get(next)! - 1;
      indegree.set(next, nextIn);
      if (nextIn === 0 && !visited.has(next)) {
        queue.push(next);
      }
    }
  }

  for (const id of order) {
    if (!rank.has(id)) {
      rank.set(id, 0);
    }
  }

  const layerBuckets = new Map<number, string[]>();
  for (const id of order) {
    const r = rank.get(id) || 0;
    const bucket = layerBuckets.get(r) || [];
    bucket.push(id);
    layerBuckets.set(r, bucket);
  }

  const sortedRanks = Array.from(layerBuckets.keys()).sort((a, b) => a - b);
  const layers = sortedRanks.map((r) => layerBuckets.get(r)!);
  const nodes: Array<Node<DagNodeData>> = [];
  const edges: Edge[] = [];

  for (let layerIdx = 0; layerIdx < layers.length; layerIdx += 1) {
    const column = layers[layerIdx]!;
    for (let rowIdx = 0; rowIdx < column.length; rowIdx += 1) {
      const id = column[rowIdx]!;
      const raw = byId.get(id)!;
      const nodeType = String(raw.type || "tool");
      const status = stepStatuses[id] || String(raw.status || "idle");
      const label = String(raw.name || id);
      nodes.push({
        id,
        position: { x: layerIdx * NODE_X_SPACING, y: rowIdx * NODE_Y_SPACING },
        data: {
          label,
          nodeType,
          status,
          next: typeof raw.next === "string" && raw.next.trim() ? raw.next.trim() : null,
          config: raw.config ? { ...raw.config } : {},
        },
      });
    }
  }

  for (const id of order) {
    for (const target of adj.get(id)!) {
      edges.push({
        id: `e-${id}-${target}`,
        source: id,
        target,
        animated: (stepStatuses[id] || "") === "running",
      });
    }
  }

  return { nodes, edges, layers };
}

export function serializeDagNodes(
  nodes: Array<Node<DagNodeData>>,
  edges: Edge[],
): Array<Record<string, unknown>> {
  const outgoing = new Map<string, string[]>();
  for (const edge of edges) {
    const list = outgoing.get(edge.source) || [];
    if (!list.includes(edge.target)) list.push(edge.target);
    outgoing.set(edge.source, list);
  }
  return nodes.map((node) => {
    const targets = outgoing.get(node.id) || [];
    const next = targets[0] ?? node.data.next ?? null;
    const branches = targets.length > 1 ? targets : undefined;
    return {
      id: node.id,
      type: node.data.nodeType,
      name: node.data.label,
      config: node.data.config,
      next,
      ...(branches ? { branches } : {}),
    };
  });
}
