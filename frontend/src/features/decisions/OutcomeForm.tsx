import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";

import { decisionsApi, type Decision } from "@/api/decisions";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { Field, Problem, problemOf, useLanguage } from "./parts";

export function OutcomeForm({ decision }: { decision: Decision }) {
  const language = useLanguage();
  const client = useQueryClient();
  const measured = Boolean(decision.body.expected.target);
  const [actual, setActual] = React.useState("");
  const [happened, setHappened] = React.useState<boolean | null>(null);
  const [wrong, setWrong] = React.useState<number[]>([]);
  const [note, setNote] = React.useState("");
  const save = useMutation({
    mutationFn: () => decisionsApi.report(decision.decision_id, {
      ...(measured ? { actual } : { happened }),
      note,
      wrong_assumptions: wrong,
    }),
    onSuccess: async (result) => {
      if (!result.ok) return;
      setActual("");
      setHappened(null);
      setWrong([]);
      setNote("");
      await client.invalidateQueries({ queryKey: ["decisions"] });
    },
  });
  const title = t(language, "decisions.outcome.title");
  return (
    <form
      aria-label={title}
      className="flex flex-col gap-3 border-t border-border pt-3"
      onSubmit={(event) => {
        event.preventDefault();
        save.mutate();
      }}
    >
      {measured ? (
        <Field label={t(language, "decisions.outcome.actual")}>
          {(id) => <Input id={id} value={actual} onChange={(event) => setActual(event.target.value)} />}
        </Field>
      ) : (
        <fieldset className="flex flex-wrap gap-4 text-sm">
          <legend className="text-xs text-muted-foreground">{t(language, "decisions.outcome.happened")}</legend>
          {[true, false].map((answer) => (
            <label key={String(answer)} className="flex items-center gap-2">
              <input type="radio" name={`happened-${decision.decision_id}`} checked={happened === answer}
                onChange={() => setHappened(answer)} />
              {t(language, answer ? "decisions.outcome.yes" : "decisions.outcome.no")}
            </label>
          ))}
        </fieldset>
      )}
      {decision.body.assumptions.length > 0 ? (
        <fieldset className="flex flex-col gap-1 text-sm">
          <legend className="text-xs text-muted-foreground">{t(language, "decisions.outcome.wrong")}</legend>
          {decision.body.assumptions.map((assumption, index) => (
            <label key={index} className="flex items-center gap-2">
              <input type="checkbox" checked={wrong.includes(index)}
                onChange={(event) => setWrong(event.target.checked ? [...wrong, index] : wrong.filter((item) => item !== index))} />
              {assumption}
            </label>
          ))}
        </fieldset>
      ) : null}
      <Field label={t(language, "decisions.outcome.note")}>
        {(id) => <Input id={id} value={note} onChange={(event) => setNote(event.target.value)} />}
      </Field>
      <Problem text={problemOf(save.data, t(language, "decisions.failed"))} />
      <Button type="submit" size="sm" className="self-start"
        disabled={save.isPending || (measured ? !actual.trim() : happened === null)}>
        {t(language, decision.outcomes.length > 0 ? "decisions.outcome.correct" : "decisions.outcome.save")}
      </Button>
    </form>
  );
}
