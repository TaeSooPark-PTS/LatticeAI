import * as React from "react";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import {
  computeBrainGrowth,
  type Brain3DEdgeInput,
  type Brain3DNodeInput,
  type FiringTrace,
} from "./brainGrowth";
import { spatialLayout } from "./spatialLayout";
import { SpatialQuality } from "../shell/useSpatialLayout";
import type { CameraPreset, SpatialCamera } from "./SpatialCamera";
import { Brain3DSceneController } from "./Brain3DScene";
import { detectWebGLSupport, prefersReducedMotion } from "./webglSupport";

export type Brain3DCanvasProps = {
  spatialData?: unknown;
  preset?: CameraPreset;
  presetSignal?: number;
  cameraRef?: React.RefObject<Pick<SpatialCamera, "snapshot" | "restore"> | null>;

  nodes: Brain3DNodeInput[];
  edges: Brain3DEdgeInput[];
  selectedId?: string | null;
  onSelectNode?: (nodeId: string | null) => void;
  showSuperseded?: boolean;
  firingTrace?: FiringTrace | null;
  intensity?: number;
  resetSignal?: number;
  variant?: "explorer" | "ambient";
  language: Language;
  className?: string;
  fallback?: React.ReactNode;
  labels?: ReadonlyMap<string, string>;
};

export const CONTEXT_RESTORE_GRACE_MS = 3000;

const NO_LABELS: ReadonlyMap<string, string> = new Map();

export function Brain3DCanvas({
  nodes,
  spatialData,
  preset,
  presetSignal,
  cameraRef,
  edges,
  selectedId = null,
  onSelectNode,
  showSuperseded = true,
  firingTrace = null,
  intensity = 0.65,
  resetSignal = 0,
  variant = "explorer",
  language,
  className,
  fallback,
  labels = NO_LABELS,
}: Brain3DCanvasProps) {
  const theme = useAppStore((state) => state.theme);
  const paletteRevision = useAppStore((state) => state.paletteRevision);
  const hostRef = React.useRef<HTMLDivElement | null>(null);
  const controllerRef = React.useRef<Brain3DSceneController | null>(null);
  const [webglReady, setWebglReady] = React.useState<boolean>(() => detectWebGLSupport());
  const [contextLost, setContextLost] = React.useState(false);
  const growth = React.useMemo(() => computeBrainGrowth(nodes.length, edges.length), [nodes.length, edges.length]);
  const quality = React.useContext(SpatialQuality);
  const { points, hulls, snapshot } = React.useMemo(
    () => spatialLayout(nodes, growth, spatialData), [nodes, growth, spatialData],
  );
  const onSelectRef = React.useRef(onSelectNode);
  onSelectRef.current = onSelectNode;

  React.useEffect(() => {
    if (!webglReady || !hostRef.current) return;
    let controller: Brain3DSceneController | null = null;
    try {
      controller = new Brain3DSceneController({
        container: hostRef.current,
        isDark: theme === "dark",
        ambientOnly: variant === "ambient",
        quality,
        reducedMotion: prefersReducedMotion(),
        onSelectNode: (id) => onSelectRef.current?.(id),
        onContextLost: () => setContextLost(true),
        onContextRestored: () => setContextLost(false),
      });
      controllerRef.current = controller;
    } catch {
      setWebglReady(false);
    }
    return () => {
      controller?.dispose();
      controllerRef.current = null;
    };
  }, [webglReady, variant, quality]);

  React.useEffect(() => {
    if (!cameraRef) return;
    cameraRef.current = controllerRef.current?.orbit ?? null;
    return () => { cameraRef.current = null; };
  }, [cameraRef, quality, variant, webglReady]);

  React.useEffect(() => {
    if (!contextLost || !webglReady) return;
    const timer = window.setTimeout(() => setWebglReady(false), CONTEXT_RESTORE_GRACE_MS);
    return () => window.clearTimeout(timer);
  }, [contextLost, webglReady]);

  React.useEffect(() => {
    controllerRef.current?.setTheme(theme === "dark");
  }, [theme, paletteRevision]);

  React.useEffect(() => {
    controllerRef.current?.updateGraph(points, edges, growth, showSuperseded, hulls);
  }, [points, edges, growth, showSuperseded, hulls, quality, variant]);

  React.useEffect(() => {
    controllerRef.current?.setSelection(selectedId);
  }, [selectedId, quality, variant]);

  React.useEffect(() => {
    if (preset) controllerRef.current?.setPreset(preset);
  }, [preset, presetSignal, quality, variant, selectedId]);

  React.useEffect(() => {
    controllerRef.current?.setLabels(labels);
  }, [labels, quality, variant]);

  React.useEffect(() => {
    const stale = snapshot && firingTrace?.snapshotId && snapshot !== firingTrace.snapshotId;
    controllerRef.current?.setFiring(stale ? null : firingTrace, intensity);
  }, [firingTrace, snapshot, intensity, quality, variant]);

  React.useEffect(() => {
    if (resetSignal > 0) controllerRef.current?.resetCamera();
  }, [resetSignal]);

  if (!webglReady) {
    if (fallback) return <>{fallback}</>;
    return (
      <div
        className={`brain-3d-fallback ${className || ""}`.trim()}
        data-testid={variant === "ambient" ? "brain-ambient-3d-fallback" : "brain-graph-3d-fallback"}
        data-stage={growth.stage}
        aria-hidden={variant === "ambient" ? true : undefined}
      >
        {variant === "explorer" ? (
          <span>{t(language, "graph.canvas3d.fallback")}</span>
        ) : null}
      </div>
    );
  }

  return (
    <div
      ref={hostRef}
      className={`brain-3d-host ${variant === "ambient" ? "is-ambient" : "is-explorer"} ${className || ""}`.trim()}
      data-testid={variant === "ambient" ? "brain-ambient-3d" : "brain-graph-3d"}
      data-stage={growth.stage}
      data-snapshot={snapshot}
      data-nodes={growth.nodeCount}
      data-edges={growth.edgeCount}
      role={variant === "explorer" ? "region" : undefined}
      aria-label={variant === "explorer" ? t(language, "graph.canvas3d.aria") : undefined}
      aria-hidden={variant === "ambient" ? true : undefined}
    >
      {variant === "explorer" ? (
        <div role="status">
          {contextLost ? (
            <div className="brain-3d-context-lost">{t(language, "graph.canvas3d.contextLost")}</div>
          ) : null}
        </div>
      ) : null}
      {variant === "explorer" ? (
        <div className="brain-3d-hemisphere-legend" aria-hidden="true">
          <span>{t(language, "graph.hemisphere.left")}</span>
          <span>{t(language, "graph.hemisphere.right")}</span>
        </div>
      ) : null}
    </div>
  );
}
