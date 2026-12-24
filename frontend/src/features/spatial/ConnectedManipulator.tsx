import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import "@/i18n/manipulate";
import { getSpatialGraph, type SpatialGraph } from "@/api/spatial";
import type { Brain3DEdgeInput, Brain3DNodeInput } from "@/features/brain3d/brainGrowth";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import GraphManipulator from "./GraphManipulator";
import { VISIBLE_BUDGETS } from "./manipulation/ManipulationScene";

export type PickedNode = { id: string; title: string; type: string; updated_at: string };

export function expandSpatialGraph(graph: SpatialGraph): { nodes: Brain3DNodeInput[]; edges: Brain3DEdgeInput[] } {
  const replaced = new Set(graph.superseded);
  const nodes = graph.ids.map((id, index) => ({
    id,
    label: graph.labels[index]!,
    type: graph.types[graph.node_types[index]!]!,
    importance: graph.importance[index],
    updatedAt: graph.updated_at[index],
    superseded: replaced.has(index),
    raw: {
      community_index: graph.communities[index],
      position3d: {
        x: graph.positions[index * 3],
        y: graph.positions[index * 3 + 1],
        z: graph.positions[index * 3 + 2],
      },
    },
  }));
  const edges: Brain3DEdgeInput[] = [];
  for (let link = 0; link < graph.links.length; link += 2) {
    edges.push({ source: graph.ids[graph.links[link]!]!, target: graph.ids[graph.links[link + 1]!]! });
  }
  return { nodes, edges };
}

export default function ConnectedManipulator({ onSelect, ...shown }: Omit<React.ComponentProps<typeof GraphManipulator>, "onSelect" | "onBudget"> & {
  onSelect: (id: string | null, node?: PickedNode) => void;
}) {
  const workspace = useAppStore((state) => state.workspaceId);
  const [limit, setLimit] = React.useState<number>(VISIBLE_BUDGETS[1]);
  const query = useQuery({
    queryKey: ["spatialGraph", workspace, limit],
    queryFn: async ({ signal }) => {
      const result = await getSpatialGraph(limit, signal);
      if (!result.ok) throw new Error(result.error);
      return result.data;
    },
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
    placeholderData: (previous, from) => (from?.queryKey[1] === workspace ? previous : undefined),
  });
  const graph = query.data;
  const whole = React.useMemo(() => (graph ? expandSpatialGraph(graph) : null), [graph]);
  const byId = React.useMemo(() => new Map(whole?.nodes.map((node) => [node.id, node])), [whole]);
  const more = graph?.truncated === true;

  if (query.isPending) return <p role="status">{t(shown.language, "manipulate.loading")}</p>;
  return (
    <>
      {query.isError ? <p role="alert">{t(shown.language, "manipulate.partial")}</p> : null}
      {query.isFetching ? <p>{t(shown.language, "manipulate.loading")}</p> : null}
      <GraphManipulator
        {...shown}
        {...(whole ? { ...whole, spatialData: graph } : {})}
        onBudget={(nodes) => { if (more && nodes > limit) setLimit(nodes); }}
        onSelect={(id) => {
          const node = id === null ? undefined : byId.get(id);
          onSelect(id, node && { id: node.id, title: node.label, type: node.type, updated_at: node.updatedAt! });
        }}
      />
    </>
  );
}
