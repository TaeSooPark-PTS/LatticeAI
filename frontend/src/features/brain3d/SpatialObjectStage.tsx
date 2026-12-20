import { lazy, Suspense, useContext, useState, type ReactNode } from "react";
import { SpatialQuality } from "../shell/useSpatialLayout";
import { detectWebGLSupport, prefersReducedMotion } from "./webglSupport";
import type { AssetName } from "./SceneAssetLoader";

const Viewport = lazy(() => import("./ObjectViewport"));

export type ObjectProps = { asset: AssetName; label: string; active?: boolean };

export function SpatialObjectStage({ fallback, ...props }: ObjectProps & { fallback?: ReactNode }) {
  const [failed, setFailed] = useState(false);
  const quality = useContext(SpatialQuality);
  const alternative = fallback ?? <div className="spatial-object" role="img" aria-label={props.label}>{props.label}</div>;
  if (failed || quality === "reduced" || prefersReducedMotion() || !detectWebGLSupport()) return alternative;
  return (
    <Suspense fallback={alternative}>
      <Viewport {...props} quality={quality} onFailure={setFailed} />
    </Suspense>
  );
}
