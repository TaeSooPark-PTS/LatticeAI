import { Button } from "@/components/ui/button";
import type { WorkflowStep } from "@/api/workflowRuns";
import { t, type Language } from "@/i18n";
import { runStatusLabel } from "./actHelpers";

export type StepAction = {
  kind: "approve" | "retry";
  step: string;
};

export default function StepTimeline({
  steps, language, pending, onAction,
}: {
  steps: WorkflowStep[];
  language: Language;
  pending: boolean;
  onAction: (action: StepAction) => void;
}) {
  if (steps.length === 0) {
    return <p role="status" className="text-sm text-muted-foreground">{t(language, "act.history.noSteps")}</p>;
  }
  return (
    <ol className="m-0 list-none divide-y divide-border rounded-md border border-border p-0">
      {steps.map((step) => (
        <li key={step.id} className="space-y-1 px-3 py-2" data-testid={`workflow-step-${step.id}`}>
          <div className="flex flex-wrap items-baseline justify-between gap-2 text-sm">
            <span className="min-w-0 break-all font-medium">{step.id}</span>
            <span className="text-muted-foreground">{runStatusLabel(step.status, language)}</span>
          </div>
          <p className="text-xs tabular-nums text-muted-foreground">
            {t(language, "act.inspector.stepCounts", { attempts: step.attempts, receipts: step.receipt_count })}
            {step.started_at !== null && step.finished_at !== null
              ? ` · ${t(language, "act.inspector.duration", { seconds: Math.max(0, step.finished_at - step.started_at).toFixed(2) })}`
              : ""}
          </p>
          {step.error ? <p className="text-xs">{step.error}</p> : null}
          {step.brain_references.length ? (
            <p className="break-all text-xs text-muted-foreground">
              {t(language, "act.inspector.brainReferences", { nodes: step.brain_references.join(", ") })}
            </p>
          ) : null}
          <div className="flex flex-wrap gap-2">
            {step.can_approve ? (
              <Button size="sm" variant="outline" disabled={pending} onClick={() => onAction({ kind: "approve", step: step.id })}>
                {t(language, "act.inspector.approveStep")}
              </Button>
            ) : null}
            {step.can_retry ? (
              <Button size="sm" variant="outline" disabled={pending} onClick={() => onAction({ kind: "retry", step: step.id })}>
                {t(language, "act.inspector.retryStep", { remaining: step.manual_retries_remaining })}
              </Button>
            ) : null}
          </div>
        </li>
      ))}
    </ol>
  );
}
