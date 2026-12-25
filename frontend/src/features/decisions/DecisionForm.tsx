import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";

import { decisionsApi, type Comparator, type Decision } from "@/api/decisions";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/i18n";
import { CalibrationReminder } from "./CalibrationPanel";
import { Field, KnowledgePicker, lines, Problem, problemOf, selectClass, useLanguage, type Picked } from "./parts";

export function DecisionForm({ replaces, onDone }: { replaces: Decision | null; onDone: () => void }) {
  const language = useLanguage();
  const client = useQueryClient();
  const before = replaces?.body;
  const [title, setTitle] = React.useState(before?.title ?? "");
  const [options, setOptions] = React.useState(before?.options.join("\n") ?? "");
  const [chosen, setChosen] = React.useState(before?.chosen ?? 0);
  const [reason, setReason] = React.useState("");
  const [assumptions, setAssumptions] = React.useState(before?.assumptions.join("\n") ?? "");
  const [expected, setExpected] = React.useState("");
  const [comparator, setComparator] = React.useState<Comparator | "none">("none");
  const [target, setTarget] = React.useState("");
  const [probability, setProbability] = React.useState("70");
  const [reviewOn, setReviewOn] = React.useState("");
  const [shared, setShared] = React.useState(replaces?.shared ?? false);
  const [evidence, setEvidence] = React.useState<Picked[]>([]);
  const choices = lines(options);
  const save = useMutation({
    mutationFn: () => decisionsApi.record({
      title,
      options: choices,
      chosen,
      reason,
      assumptions: lines(assumptions),
      expected,
      probability: Number(probability),
      target: comparator === "none" ? null : { comparator, text: target },
      review_on: reviewOn,
      evidence: evidence.map(({ node_id }) => ({ node_id })),
      shared,
      replaces: replaces?.decision_id ?? null,
    }),
    onSuccess: async (result) => {
      if (!result.ok) return;
      await client.invalidateQueries({ queryKey: ["decisions"] });
      onDone();
    },
  });
  const ready = title.trim() && choices.length > 1 && expected.trim() && reviewOn.trim() && probability.trim();
  return (
    <form
      aria-label={t(language, "decisions.new")}
      className="flex flex-col gap-3 rounded-md border border-border p-3"
      onSubmit={(event) => {
        event.preventDefault();
        save.mutate();
      }}
    >
      {replaces ? <p className="text-sm">{t(language, "decisions.replacing", { title: replaces.body.title })}</p> : null}
      <Field label={t(language, "decisions.form.title")}>
        {(id) => <Input id={id} value={title} onChange={(event) => setTitle(event.target.value)} />}
      </Field>
      <Field label={t(language, "decisions.form.options")}>
        {(id) => <Textarea id={id} className="min-h-20" value={options} onChange={(event) => setOptions(event.target.value)} />}
      </Field>
      <Field label={t(language, "decisions.form.chosen")}>
        {(id) => (
          <select id={id} className={selectClass} value={chosen} onChange={(event) => setChosen(Number(event.target.value))}>
            {choices.map((option, index) => <option key={index} value={index}>{option}</option>)}
          </select>
        )}
      </Field>
      <Field label={t(language, "decisions.form.reason")}>
        {(id) => <Input id={id} value={reason} onChange={(event) => setReason(event.target.value)} />}
      </Field>
      <Field label={t(language, "decisions.form.assumptions")}>
        {(id) => <Textarea id={id} className="min-h-20" value={assumptions} onChange={(event) => setAssumptions(event.target.value)} />}
      </Field>
      <KnowledgePicker label={t(language, "decisions.evidence")} value={evidence} onChange={setEvidence} />
      <Field label={t(language, "decisions.form.expected")}>
        {(id) => (
          <Input id={id} value={expected} placeholder={t(language, "decisions.form.expectedPlaceholder")}
            onChange={(event) => setExpected(event.target.value)} />
        )}
      </Field>
      <div className="flex flex-wrap gap-3">
        <Field label={t(language, "decisions.form.comparator")}>
          {(id) => (
            <select id={id} className={selectClass} value={comparator}
              onChange={(event) => setComparator(event.target.value as Comparator | "none")}>
              {["none", "at_most", "at_least", "equal"].map((kind) => (
                <option key={kind} value={kind}>{t(language, `decisions.form.comparator.${kind}`)}</option>
              ))}
            </select>
          )}
        </Field>
        {comparator === "none" ? null : (
          <Field label={t(language, "decisions.form.target")}>
            {(id) => (
              <Input id={id} value={target} placeholder={t(language, "decisions.form.targetPlaceholder")}
                onChange={(event) => setTarget(event.target.value)} />
            )}
          </Field>
        )}
      </div>
      <div className="flex flex-wrap gap-3">
        <Field label={t(language, "decisions.form.probability")}>
          {(id) => (
            <Input id={id} type="number" min={0} max={100} step={1} value={probability}
              onChange={(event) => setProbability(event.target.value)} />
          )}
        </Field>
        <Field label={t(language, "decisions.form.reviewOn")}>
          {(id) => (
            <Input id={id} value={reviewOn} placeholder={t(language, "decisions.form.reviewPlaceholder")}
              onChange={(event) => setReviewOn(event.target.value)} />
          )}
        </Field>
      </div>
      <CalibrationReminder probability={probability} />
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={shared} onChange={(event) => setShared(event.target.checked)} />
        {t(language, "decisions.form.shared")}
      </label>
      <Problem text={problemOf(save.data, t(language, "decisions.failed"))} />
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" disabled={!ready || save.isPending}>{t(language, "decisions.form.save")}</Button>
        <Button type="button" variant="ghost" onClick={onDone}>{t(language, "decisions.cancel")}</Button>
        <span className="text-xs text-muted-foreground">{t(language, "decisions.form.saveHint")}</span>
      </div>
    </form>
  );
}
