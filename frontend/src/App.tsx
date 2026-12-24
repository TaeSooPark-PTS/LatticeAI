import * as React from "react";
import { readProductFlowComplete } from "@/components/productFlowState";
import { useAppStore } from "@/store/appStore";
import { CoreServiceUnavailableBanner } from "@/components/CoreServiceUnavailableBanner";
import { ActionableErrorHost } from "@/components/ActionableErrorDialog";
import { CommandPaletteHost } from "@/features/command/CommandPaletteHost";
import { LazyRoute } from "@/components/ErrorBoundary";
import { AdminRouteView, PageLoader, resolveAppRoute } from "@/AppRouteView";
import { useAppBootstrap } from "@/hooks/useAppBootstrap";
import { adoptAppearance } from "@/features/theme/appearance";
import { SpatialShell } from "@/features/shell/SpatialShell";

const ProductFlow = React.lazy(() =>
  import("@/components/ProductFlow").then((module) => ({ default: module.ProductFlow })),
);

export default function App() {
  const { language, rawRoute, parsed, brainState, intensity, setBrain } = useAppBootstrap();
  const workspaceId = useAppStore((state) => state.workspaceId);
  const [flowComplete, setFlowComplete] = React.useState(readProductFlowComplete);

  React.useEffect(() => {
    if (flowComplete) void adoptAppearance("same");
  }, [flowComplete]);

  if (!flowComplete) {
    return (
      <LazyRoute language={language} resetKey="onboarding" fallback={<PageLoader language={language} />}>
        <ProductFlow onComplete={() => setFlowComplete(true)} />
      </LazyRoute>
    );
  }

  const resolved = resolveAppRoute({
    rawRoute,
    parsed,
    brainState,
    intensity,
    onBrainChange: setBrain,
  });

  return (
    <div className="brain-space" key={workspaceId}>
      <div className="brain-field" />
      <CoreServiceUnavailableBanner />
      <ActionableErrorHost />
      <CommandPaletteHost language={language} />
      {resolved.kind === "admin" ? (
        <AdminRouteView language={language} rawRoute={rawRoute} />
      ) : (
        <SpatialShell active={resolved.active} contentOwnsMain={resolved.contentOwnsMain}>
          <LazyRoute language={language} resetKey={rawRoute} fallback={<PageLoader language={language} />}>
            {resolved.element}
          </LazyRoute>
        </SpatialShell>
      )}
    </div>
  );
}
