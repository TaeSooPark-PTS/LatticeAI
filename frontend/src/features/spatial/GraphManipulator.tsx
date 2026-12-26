import { storedMs } from "@/lib/storedTime";
import * as React from "react";
import "@/i18n/manipulate";
import "./manipulate.css";
import { computeBrainGrowth, isSupersededNode, type Brain3DEdgeInput, type Brain3DNodeInput } from "@/features/brain3d/brainGrowth";
import { spatialLayout } from "@/features/brain3d/spatialLayout";
import { scenePalette } from "@/features/brain3d/scenePalette";
import { detectWebGLSupport } from "@/features/brain3d/webglSupport";
import { t, type Language } from "@/i18n";
import { fmtNumber } from "@/lib/utils";
import { useAppStore } from "@/store/appStore";
import { GraphModel, type TimeRange } from "./manipulation/graphModel";
import {
  FRAME_BUDGETS,
  ManipulationScene,
  VISIBLE_BUDGETS,
  type SceneBudget,
  type SceneStats,
} from "./manipulation/ManipulationScene";

type ClusterKey = "community" | "type";

const TIME_STEPS = 1000;
const STATS_INTERVAL_MS = 250;

function clusterName(node: Brain3DNodeInput, key: ClusterKey): string {
  const community = node.raw?.community_id ?? node.raw?.community_index;
  return key === "community" && (typeof community === "string" || typeof community === "number")
    ? String(community)
    : node.type;
}

export default function GraphManipulator({ nodes, edges, spatialData, showSuperseded, onSelect, onBudget, language }: {
  nodes: Brain3DNodeInput[];
  edges: Brain3DEdgeInput[];
  spatialData: unknown;
  showSuperseded: boolean;
  onSelect: (id: string | null) => void;
  onBudget?: (nodes: number) => void;
  language: Language;
}) {
  const theme = useAppStore((state) => state.theme);
  const paletteRevision = useAppStore((state) => state.paletteRevision);
  const host = React.useRef<HTMLDivElement>(null);
  const scene = React.useRef<ManipulationScene | null>(null);
  const select = React.useRef(onSelect);
  select.current = onSelect;
  const [clusterKey, setClusterKey] = React.useState<ClusterKey>("community");
  const [budget, setBudget] = React.useState<SceneBudget>({ nodes: VISIBLE_BUDGETS[1], fps: 60, rotate: false });
  const budgetRef = React.useRef(budget);
  budgetRef.current = budget;
  const [stats, setStats] = React.useState<SceneStats | null>(null);
  const [failed, setFailed] = React.useState(() => !detectWebGLSupport());
  const [, changed] = React.useReducer((value: number) => value + 1, 0);

  const model = React.useMemo(() => {
    const kept = showSuperseded ? nodes : nodes.filter((node) => !isSupersededNode(node));
    const { points } = spatialLayout(kept, computeBrainGrowth(kept.length, edges.length), spatialData);
    const { active } = scenePalette();
    return new GraphModel(
      points.map((point, index) => ({
        point,
        cluster: clusterName(kept[index]!, clusterKey),
        time: storedMs(kept[index]!.updatedAt),
      })),
      edges,
      [active.r, active.g, active.b],
    );
  }, [nodes, edges, spatialData, showSuperseded, clusterKey, theme, paletteRevision]);

  React.useEffect(() => {
    if (failed) return undefined;
    let shownAt = -Infinity;
    let timer = 0;
    try {
      const next = new ManipulationScene(
        host.current!,
        model,
        { group: (count) => t(language, "manipulate.groupLabel", { count: fmtNumber(count) }) },
        budgetRef.current,
        {
          changed: () => {
            const [only, ...rest] = model.selected;
            select.current(only !== undefined && !rest.length ? model.nodes[only]!.point.id : null);
            changed();
          },
          drawn: (value) => {
            window.clearTimeout(timer);
            const wait = shownAt + STATS_INTERVAL_MS - performance.now();
            const show = () => {
              shownAt = performance.now();
              setStats(value);
            };
            if (wait <= 0) show();
            else timer = window.setTimeout(show, wait);
          },
          lost: () => setFailed(true),
        },
      );
      scene.current = next;
      return () => {
        window.clearTimeout(timer);
        next.dispose();
        scene.current = null;
      };
    } catch {
      setFailed(true);
      return undefined;
    }
  }, [model, language, failed]);

  if (failed) return <p role="status">{t(language, "manipulate.unsupported")}</p>;

  const edit = (action: (target: GraphModel) => void) => () => {
    action(model);
    scene.current!.refresh();
    changed();
  };
  const spend = (part: Partial<SceneBudget>) => {
    const next = { ...budget, ...part };
    setBudget(next);
    if (part.nodes) onBudget?.(part.nodes);
    scene.current!.setBudget(next);
  };
  const [first = 0, last = 0] = model.timeBounds ?? [];
  const range = model.range ?? [first, last];
  const step = (last - first) / TIME_STEPS;
  const slice = (edge: 0 | 1, raw: string) => {
    const value = first + Number(raw) * step;
    const next: TimeRange = edge ? [Math.min(range[0], value), value] : [value, Math.max(range[1], value)];
    edit((target) => target.slice(next[0] <= first && next[1] >= last ? null : next))();
  };
  const day = (value: number) => new Date(value).toLocaleDateString(language);
  const chosen = [...model.selected];
  const spreading = chosen.length > 0 && chosen.every((index) => model.isSpread(index));

  return (
    <div className="graph-manipulator" data-testid="graph-manipulator">
      <div className="studio-row" role="toolbar" aria-label={t(language, "manipulate.toolbar")}>
        <button type="button" disabled={chosen.length < 2} onClick={edit((target) => target.groupSelected())}>
          {t(language, "manipulate.group", { count: chosen.length })}
        </button>
        <button type="button" onClick={edit((target) => target.groupClusters())}>{t(language, "manipulate.groupAll")}</button>
        <button type="button" disabled={!model.grouped} onClick={edit((target) => target.ungroup())}>
          {t(language, "manipulate.ungroup")}
        </button>
        <button type="button" aria-pressed={spreading} disabled={!chosen.length} onClick={edit((target) => target.spreadSelected())}>
          {t(language, "manipulate.spread")}
        </button>
        <button type="button" onClick={edit((target) => target.reset())}>{t(language, "manipulate.reset")}</button>
        <button type="button" onClick={() => scene.current!.fit()}>{t(language, "manipulate.fit")}</button>
      </div>
      <div className="studio-row">
        <label>
          {t(language, "manipulate.cluster")}
          <select value={clusterKey} onChange={(event) => setClusterKey(event.target.value as ClusterKey)}>
            <option value="community">{t(language, "manipulate.cluster.community")}</option>
            <option value="type">{t(language, "manipulate.cluster.type")}</option>
          </select>
        </label>
        <label>
          {t(language, "manipulate.separate")}
          <input
            type="range"
            min="0"
            max="3"
            step="0.1"
            value={model.separation}
            onChange={(event) => edit((target) => target.separate(Number(event.target.value)))()}
          />
        </label>
        <label>
          {t(language, "manipulate.nodes")}
          <select value={budget.nodes} onChange={(event) => spend({ nodes: Number(event.target.value) })}>
            {VISIBLE_BUDGETS.map((value) => <option key={value} value={value}>{fmtNumber(value)}</option>)}
          </select>
        </label>
        <label>
          {t(language, "manipulate.fps")}
          <select value={budget.fps} onChange={(event) => spend({ fps: Number(event.target.value) })}>
            {FRAME_BUDGETS.map((value) => (
              <option key={value} value={value}>{value ? t(language, "manipulate.fps.rate", { fps: value }) : t(language, "manipulate.fps.still")}</option>
            ))}
          </select>
        </label>
        <label>
          <input type="checkbox" checked={budget.rotate} disabled={!budget.fps} onChange={(event) => spend({ rotate: event.target.checked })} />
          {t(language, "manipulate.rotate")}
        </label>
      </div>
      {model.timeBounds ? (
        <div className="studio-row">
          {([0, 1] as const).map((edge) => (
            <label key={edge}>
              {t(language, edge ? "manipulate.until" : "manipulate.since", { date: day(range[edge]) })}
              <input
                type="range"
                min="0"
                max={TIME_STEPS}
                value={Math.round((range[edge] - first) / step)}
                onChange={(event) => slice(edge, event.target.value)}
              />
            </label>
          ))}
          {model.range && model.undated ? (
            <span>{t(language, "manipulate.undated", { count: fmtNumber(model.undated) })}</span>
          ) : null}
        </div>
      ) : null}
      <div
        ref={host}
        className="brain-3d-host is-explorer"
        tabIndex={0}
        role="application"
        aria-label={t(language, "manipulate.aria")}
        aria-describedby="manipulate-help"
        onKeyDown={(event) => {
          const yaw = Number(event.key === "ArrowRight") - Number(event.key === "ArrowLeft");
          const pitch = Number(event.key === "ArrowUp") - Number(event.key === "ArrowDown");
          const zoom = event.key === "+" || event.key === "=" ? 0.85 : event.key === "-" ? 1.18 : 1;
          if (event.key === "Escape") {
            edit((target) => target.select([]))();
            onSelect(null);
          } else if (yaw || pitch || zoom !== 1) {
            event.preventDefault();
            scene.current!.orbit(yaw * 0.15, pitch * 0.12, zoom);
          }
        }}
      />
      <p id="manipulate-help">{t(language, "manipulate.help")}</p>
      {stats ? (
        <p role="status">
          {t(language, "manipulate.stats", {
            visible: fmtNumber(stats.visible),
            view: fmtNumber(stats.inView),
            total: fmtNumber(model.count),
            links: fmtNumber(stats.links),
            allLinks: fmtNumber(model.links.length / 2),
            groups: fmtNumber(model.grouped),
          })}
        </p>
      ) : null}
    </div>
  );
}
