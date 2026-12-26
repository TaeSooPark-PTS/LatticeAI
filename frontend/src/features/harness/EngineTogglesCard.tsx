import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Cpu, Power } from "lucide-react";
import type { ActionableError } from "@/api/actionable";
import { latticeApi } from "@/api/client";
import type { HarnessEngineId, HarnessEngineState, HarnessEngineStatus } from "@/api/harness";
import { EmptyState, LoadingPanel } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t, type Language } from "@/i18n";
import "@/i18n/harness";
import { showActionableError } from "@/store/actionableErrorStore";
import { useAppStore } from "@/store/appStore";

const HARNESS_ENGINES_KEY = ["harness", "engines"] as const;

export function formatMemoryBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 1) return `${gb.toFixed(2)} GB`;
  const mb = Math.max(1, Math.round(bytes / (1024 * 1024)));
  return `${mb} MB`;
}

function stateBadgeVariant(state: HarnessEngineState): "success" | "warning" | "danger" | "muted" {
  if (state === "loaded") return "success";
  if (state === "starting" || state === "stopping") return "warning";
  if (state === "failed") return "danger";
  return "muted";
}

function engineMemoryLabel(engine: HarnessEngineStatus, language: Language): string {
  const resident = engine.state === "loaded" || engine.state === "starting";
  if (!resident || !engine.memory || engine.memory.bytes <= 0) {
    return t(language, "harness.engines.noMemory");
  }
  const memory = formatMemoryBytes(engine.memory.bytes);
  return t(
    language,
    engine.memory.estimated ? "harness.engines.memoryEstimated" : "harness.engines.memory",
    { memory },
  );
}

export class EngineCommandError extends Error {
  readonly actionable: ActionableError;

  constructor(actionable: ActionableError) {
    super(actionable.detail ?? actionable.message);
    this.name = "EngineCommandError";
    this.actionable = actionable;
  }
}

export function engineCommandActionable(
  status: number,
  detail?: string,
  actionable?: ActionableError,
): ActionableError {
  if (actionable) return actionable;
  const offline = status === 0;
  return {
    code: offline ? "backend_offline" : "internal",
    action: offline ? "reconnect_backend" : "retry",
    message: detail ?? "",
    remediation_steps: [],
    recommended_models: [],
    retryable: true,
    action_target: null,
    detail,
  };
}

export function toEngineActionable(error: unknown): ActionableError {
  if (error instanceof EngineCommandError) return error.actionable;
  return engineCommandActionable(0, error instanceof Error ? error.message : String(error));
}

type EngineToggle = { engine: HarnessEngineId; command: "on" | "off" };

export function useHarnessEngines() {
  return useQuery({
    queryKey: HARNESS_ENGINES_KEY,
    queryFn: latticeApi.harnessEngines,
    retry: false,
    staleTime: 15_000,
  });
}

export function EngineTogglesCard({ showUnavailable = false }: { showUnavailable?: boolean }) {
  const language = useAppStore((state) => state.language);
  const queryClient = useQueryClient();
  const query = useHarnessEngines();
  const [pendingEngine, setPendingEngine] = React.useState<HarnessEngineId | null>(null);
  const toggle = useMutation({
    mutationFn: async ({ engine, command }: EngineToggle) => {
      const result = await latticeApi.harnessEngineCommand(engine, command);
      if (!result.ok) {
        throw new EngineCommandError(
          engineCommandActionable(result.status, result.error, result.actionable),
        );
      }
      return result;
    },
    onMutate: ({ engine }) => setPendingEngine(engine),
    onError: (error, variables) => {
      showActionableError(toEngineActionable(error), () => toggle.mutate(variables));
    },
    onSettled: () => {
      setPendingEngine(null);
      void queryClient.invalidateQueries({ queryKey: HARNESS_ENGINES_KEY });
    },
  });

  const report = query.data?.data;
  if (!report || !Array.isArray(report.engines)) {
    if (!showUnavailable) return null;
    if (query.isLoading) return <LoadingPanel title={t(language, "harness.engines.title")} />;
    return <EmptyState title={t(language, "harness.engines.title")} detail={t(language, "harness.engines.unavailable")} />;
  }

  return (
    <Card data-testid="harness-engines-card">
      <CardHeader>
        <CardTitle className="flex flex-wrap items-center justify-between gap-2">
          <span className="flex items-center gap-2">
            <Cpu className="h-4 w-4" aria-hidden="true" />
            {t(language, "harness.engines.title")}
          </span>
          <Badge variant="muted" data-testid="harness-engines-total-memory">
            {t(language, "harness.engines.totalMemory", {
              memory: formatMemoryBytes(report.resident_bytes),
            })}
          </Badge>
        </CardTitle>
        <CardDescription>{t(language, "harness.engines.description")}</CardDescription>
      </CardHeader>
      <CardContent>
        {report.engines.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t(language, "harness.engines.empty")}</p>
        ) : (
          <ul className="m-0 list-none divide-y divide-border p-0">
            {report.engines.map((item) => {
              const isOn = item.state === "loaded" || item.state === "starting";
              const busy = pendingEngine === item.engine;
              const disabled = busy || !item.controllable || item.state === "unavailable";
              return (
                <li
                  key={item.engine}
                  data-testid={`harness-engine-row-${item.engine}`}
                  className="flex flex-wrap items-center justify-between gap-3 py-3 first:pt-0 last:pb-0"
                >
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium">
                        {t(language, `harness.engines.name.${item.engine}`)}
                      </span>
                      <Badge variant={stateBadgeVariant(item.state)}>
                        {t(language, `harness.engines.state.${item.state}`)}
                      </Badge>
                      <Badge variant="muted">
                        {t(language, `harness.engines.hosting.${item.hosting}`)}
                      </Badge>
                    </div>
                    <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                      <span data-testid={`harness-engine-memory-${item.engine}`}>
                        {engineMemoryLabel(item, language)}
                      </span>
                      {item.model_id ? <span>· {item.model_id}</span> : null}
                      {item.detail ? <span>· {item.detail}</span> : null}
                    </div>
                  </div>
                  <Button
                    size="sm"
                    variant={isOn ? "outline" : "default"}
                    disabled={disabled}
                    data-testid={`harness-engine-toggle-${item.engine}`}
                    onClick={() =>
                      toggle.mutate({
                        engine: item.engine,
                        command: isOn ? "off" : "on",
                      })
                    }
                  >
                    <Power className="h-3.5 w-3.5" aria-hidden="true" />
                    {t(language, isOn ? "harness.engines.turnOff" : "harness.engines.turnOn")}
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}
