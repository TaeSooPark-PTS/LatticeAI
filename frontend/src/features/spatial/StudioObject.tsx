import { lazy, Suspense } from "react";
import type { ObjectProps } from "../brain3d/SpatialObjectStage";

const Stage = lazy(() => import("../brain3d/SpatialObjectStage").then(m => ({ default: m.SpatialObjectStage })));

export function StudioObject({ alternative, ...props }: ObjectProps & { alternative?: React.ReactNode }) {
  const fallback = alternative ?? <div className="studio-orbit" aria-hidden="true" />;
  return (
    <figure className="studio-object" data-active={props.active}>
      <Suspense fallback={fallback}><Stage {...props} fallback={fallback} /></Suspense>
      <figcaption>{props.label}</figcaption>
    </figure>
  );
}
