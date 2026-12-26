import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { workflowRunsApi } from "@/api/workflowRuns";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { downloadJson, runStatusLabel } from "./actHelpers";
import { HandOver } from "./HandOver";
import { StepProof } from "./StepProof";
import { TraceReplay } from "./TraceReplay";
import type { StepAction } from "./StepTimeline";

const StepTimeline = React.lazy(() => import("./StepTimeline"));

type Action = StepAction | { kind: "stop" | "resume" | "trace" };

export default function RunInspector({ runId, language }: { runId: string; language: Language }) {
  const qc = useQueryClient();
  const inspection = useQuery({
    queryKey: ["workflowInspection", runId],
    queryFn: () => workflowRunsApi.inspect(runId),
    refetchInterval: (query) => {
      const status = query.state.data?.data?.status;
      return status === "running" || status === "cancelling" ? 1_000 : false;
    },
  });
  const refresh = () => Promise.all(
    ["workflowInspection", "workflowRuns", "activityRuns", "workflowDefinitionRuns", "workflowReplay"]
      .map((key) => qc.invalidateQueries({ queryKey: [key] })),
  );
  const action = useMutation({
    mutationFn: async (action: Action) => {
      switch (action.kind) {
        case "approve": return workflowRunsApi.approve(runId, action.step);
        case "retry": return workflowRunsApi.retry(runId, action.step);
        case "stop": return workflowRunsApi.stop(runId);
        case "resume": return workflowRunsApi.resume(runId);
        case "trace": {
          const result = await workflowRunsApi.trace(runId);
          if (result.ok && result.data) downloadJson(result.data, `${runId}-trace`);
          return result;
        }
      }
    },
    onSettled: async (_result, _error, action) => {
      if (action.kind === "trace") return;
      await refresh();
    },
  });
  if (inspection.isPending) return <p role="status">{t(language, "ui.loading")}</p>;

  const result = inspection.data;
  const run = result?.data;
  if (!result?.ok || !run) {
    return (
      <p role="alert" className="text-sm text-muted-foreground">
        {t(language, result?.status === 404 ? "act.inspector.notFound" : "act.inspector.loadError")}
      </p>
    );
  }
  return (
    <section aria-label={t(language, "act.inspector.title")} className="space-y-2 rounded-md border border-border bg-card p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <strong className="text-sm">{runStatusLabel(run.status, language)}</strong>
        <div className="flex flex-wrap gap-2">
          {run.can_cancel ? (
            <Button size="sm" variant="outline" disabled={action.isPending} onClick={() => action.mutate({ kind: "stop" })}>
              {t(language, "act.action.stop")}
            </Button>
          ) : null}
          {run.can_resume ? (
            <Button size="sm" variant="outline" disabled={action.isPending} onClick={() => action.mutate({ kind: "resume" })}>
              {t(language, "act.inspector.resume")}
            </Button>
          ) : null}
          <Button size="sm" variant="outline" disabled={action.isPending} onClick={() => action.mutate({ kind: "trace" })}>
            {t(language, "act.inspector.export")}
          </Button>
        </div>
      </div>
      <p role="status" className={run.warning ? "text-sm text-muted-foreground" : "sr-only"}>{run.warning ?? ""}</p>
      <p role="alert" className={action.isError || action.data?.ok === false ? "text-sm" : "sr-only"}>
        {action.isError || action.data?.ok === false ? t(language, "act.inspector.actionError") : ""}
      </p>
      {run.holder ? <p className="text-sm text-muted-foreground">{t(language, "act.handoff.holder", { agent: run.holder })}</p> : null}
      {run.can_hand_over ? <HandOver runId={runId} holder={run.holder} language={language} onDone={refresh} /> : null}
      <StepProof load={() => workflowRunsApi.proof(runId)} name={runId} language={language} />
      <TraceReplay key={runId} run={run} language={language} />
      <React.Suspense fallback={<p role="status">{t(language, "ui.loading")}</p>}>
        <StepTimeline steps={run.steps} language={language} pending={action.isPending} onAction={action.mutate} />
      </React.Suspense>
    </section>
  );
}
