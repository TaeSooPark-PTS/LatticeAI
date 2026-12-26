import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Lightbulb } from "lucide-react";

import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";

export type SuggestedRule = { id: string; field?: string | null; text: string };

type Answer = { suggestions?: SuggestedRule[]; refused?: Array<{ text: string; reason: string }>; withheld_examples?: number };

export function RuleSuggestions({ specId, suggestions, language }: {
  specId: string;
  suggestions: SuggestedRule[];
  language: Language;
}) {
  const qc = useQueryClient();
  const refresh = () => Promise.all([
    qc.invalidateQueries({ queryKey: ["taskSpecDetail", specId] }),
    qc.invalidateQueries({ queryKey: ["taskSpecs"] }),
  ]);
  const ask = useMutation({ mutationFn: () => latticeApi.suggestTaskRules(specId), onSettled: refresh });
  const decide = useMutation({
    mutationFn: (choice: { ruleId: string; decision: "adopt" | "dismiss" }) =>
      latticeApi.decideTaskRule(specId, choice.ruleId, choice.decision),
    onSettled: refresh,
  });
  const answer = ask.data?.ok ? (ask.data.data as Answer) : null;
  const refused = asArray<{ text: string; reason: string }>(answer?.refused);
  const failed = [ask.data, decide.data].find((result) => result && !result.ok);
  const busy = ask.isPending || decide.isPending;
  return (
    <div className="space-y-2 border-t border-border pt-2" data-testid="rule-suggestions">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="flex items-center gap-1 text-xs font-semibold">
          <Lightbulb className="h-3.5 w-3.5" />
          {t(language, "act.taught.suggest.heading", { count: suggestions.length })}
        </p>
        <Button size="sm" variant="outline" type="button" disabled={busy} onClick={() => ask.mutate()}>
          {t(language, ask.isPending ? "act.taught.suggest.asking" : "act.taught.suggest.ask")}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{t(language, "act.taught.suggest.detail")}</p>
      <ul className="space-y-1">
        {suggestions.map((rule) => (
          <li key={rule.id} className="flex flex-wrap items-center gap-2 rounded border border-dashed border-border bg-background px-2 py-1 text-xs">
            {rule.field ? <Badge variant="muted" className="text-[10px]">{rule.field}</Badge> : null}
            <span className="min-w-[10rem] flex-1">{rule.text}</span>
            <Button size="sm" type="button" disabled={busy} onClick={() => decide.mutate({ ruleId: rule.id, decision: "adopt" })}>
              {t(language, "act.taught.suggest.adopt")}
            </Button>
            <Button size="sm" variant="ghost" type="button" disabled={busy} onClick={() => decide.mutate({ ruleId: rule.id, decision: "dismiss" })}>
              {t(language, "act.taught.suggest.dismiss")}
            </Button>
          </li>
        ))}
      </ul>
      <div role="status" className="space-y-1 text-xs text-muted-foreground">
        {answer ? <p>{t(language, "act.taught.suggest.result", { accepted: asArray(answer.suggestions).length, refused: refused.length })}</p> : null}
        {answer?.withheld_examples ? <p>{t(language, "act.taught.suggest.withheld", { count: answer.withheld_examples })}</p> : null}
        {refused.map((row, index) => (
          <p key={index}>{t(language, `act.taught.suggest.reason.${row.reason}`)}{": "}{row.text}</p>
        ))}
      </div>
      {failed ? (
        <p role="alert" className="text-xs text-destructive">
          {t(language, "act.taught.actionFailed", { detail: failed.error || String(failed.status) })}
        </p>
      ) : null}
    </div>
  );
}
