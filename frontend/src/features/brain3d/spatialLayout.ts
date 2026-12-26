import { layoutBrainHemispheres, type Brain3DNodeInput, type BrainGrowthMetrics } from "./brainGrowth";

type Position = { x: number; y: number; z: number };
export type CommunityHull = { id: string; index: number; center: Position; radius: number };

const SCENE_REACH = 2.4;

function sceneScale(nodes: Brain3DNodeInput[]) {
  let reach = SCENE_REACH;
  for (const node of nodes) {
    const point = (node.raw ?? node).position3d;
    if (position(point)) reach = Math.max(reach, Math.abs(point.x), Math.abs(point.y), Math.abs(point.z));
  }
  return SCENE_REACH / reach;
}

function scaled({ x, y, z }: Position, scale: number): Position {
  return { x: x * scale, y: y * scale, z: z * scale };
}

function position(value: unknown): value is Position {
  const point = value as Position;
  return !!point && [point.x, point.y, point.z].every(Number.isFinite);
}

function communityIndex(value: unknown, fallback?: number) {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : fallback;
}

export function spatialLayout(nodes: Brain3DNodeInput[], growth: BrainGrowthMetrics, payload?: unknown) {
  const data = payload as Record<string, unknown> | undefined;
  const graph = (data?.data ?? data) as Record<string, unknown> | undefined;
  const snapshot = graph?.snapshot_id;
  const rawHulls = graph?.community_hulls;
  const scale = sceneScale(nodes);
  const hulls: CommunityHull[] = [];
  const indices = new Map<string, number>();
  if (Array.isArray(rawHulls)) {
    rawHulls.forEach((raw, rank) => {
      if (typeof raw?.community_id !== "string" || !position(raw.center) ||
          !Number.isFinite(raw.radius) || raw.radius <= 0) return;
      const index = communityIndex(raw.community_index, rank)!;
      indices.set(raw.community_id, index);
      hulls.push({ id: raw.community_id, center: scaled(raw.center, scale), radius: raw.radius * scale, index });
    });
  }
  const normalized = nodes.map((node) => {
    const raw = node.raw ?? node;
    const point = raw.position3d;
    const id = raw.community_id;
    return {
      ...node,
      ...(position(point) ? scaled(point, scale) : {}),
      communityId: communityIndex(raw.community_index, typeof id === "string" ? indices.get(id) : node.communityId),
    };
  });
  return {
    points: layoutBrainHemispheres(normalized, growth),
    hulls,
    snapshot: typeof snapshot === "string" ? snapshot : undefined,
  };
}
