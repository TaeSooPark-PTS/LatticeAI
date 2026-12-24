import { Badge } from "@/components/ui/badge";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";

export type ProcedureStep = { action: string; args: Record<string, unknown> };

function shown(value: unknown) {
  return typeof value === "string" ? value : JSON.stringify(value);
}

export function ProcedureSteps({ steps }: { steps: ProcedureStep[] }) {
  return (
    <ol className="space-y-2 text-xs" data-testid="procedure-steps">
      {steps.map((step, index) => (
        <li key={index} className="rounded border border-border/60 bg-background p-2">
          <Badge variant="muted" className="text-[10px]">{`${index + 1}. ${step.action}`}</Badge>
          <dl className="mt-1 space-y-1">
            {Object.entries(step.args).map(([name, value]) => (
              <div key={name} className="flex gap-2">
                <dt className="shrink-0 text-muted-foreground">{name}</dt>
                <dd className="m-0 min-w-0 whitespace-pre-wrap break-words font-mono">{shown(value)}</dd>
              </div>
            ))}
          </dl>
        </li>
      ))}
    </ol>
  );
}

export function LearnedProcedureDraft({ language, payload }: { language: Language; payload: Record<string, unknown> }) {
  return (
    <section className="space-y-2 rounded-lg border border-border/60 bg-muted/20 p-3 text-xs" data-testid="learned-procedure-draft">
      <h4 className="m-0 font-semibold">{t(language, "review.learned.steps")}</h4>
      <p className="m-0 text-muted-foreground">{t(language, "review.learned.legend")}</p>
      <div className="max-h-64 overflow-y-auto">
        <ProcedureSteps steps={asArray<ProcedureStep>(payload.steps)} />
      </div>
      <h4 className="m-0 font-semibold">{t(language, "review.learned.examples")}</h4>
      <ul className="m-0 space-y-1 pl-4 text-muted-foreground">
        {asArray<string>(payload.examples).map((request, index) => <li key={index}>{request}</li>)}
      </ul>
      <p className="m-0 text-muted-foreground">
        {t(language, payload.answers_without_model ? "review.learned.saves" : "review.learned.savesSteps", { count: Number(payload.usual_llm_calls) })}
      </p>
    </section>
  );
}
