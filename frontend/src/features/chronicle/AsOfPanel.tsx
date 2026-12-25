import { localDay } from "@/lib/storedTime";
import * as React from "react";
import "@/i18n/asOf";
import { useMutation } from "@tanstack/react-query";
import { AlertTriangle, CalendarClock } from "lucide-react";

import { asOfApi, type AsOfAnswer, type AsOfFact, type AsOfLeftOut } from "@/api/asOf";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";

const day = (stamp: string | null) => (stamp ?? "").slice(0, 10);

function FactLine({ fact, note }: { fact: AsOfFact; note: string }) {
  return (
    <li className="rounded-md border border-border/60 px-3 py-2">
      <div className="font-medium">{fact.title}</div>
      {fact.summary && fact.summary !== fact.title ? <p className="text-muted-foreground">{fact.summary}</p> : null}
      <p className="text-xs text-muted-foreground">{note}</p>
    </li>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section aria-label={title} className="flex flex-col gap-2">
      <h3 className="text-sm font-semibold">{title}</h3>
      <ul className="m-0 flex list-none flex-col gap-2 p-0 text-sm">{children}</ul>
    </section>
  );
}

function Answer({ found, language }: { found: AsOfAnswer; language: Language }) {
  const { direct, paths, conflicts, left_out, learned_later } = found.answer;
  const recorded = (fact: AsOfFact) => t(language, "asOf.recorded", { day: localDay(fact.recorded_at) });
  const held = (fact: AsOfFact) =>
    [fact.valid_from ? t(language, "asOf.since", { day: day(fact.valid_from) }) : "", recorded(fact)].filter(Boolean).join(" · ");
  const why = ({ why, fact }: AsOfLeftOut) => {
    if (why === "not_yet_valid" && !fact.valid_from) return t(language, "asOf.why.undated", { day: localDay(fact.recorded_at) });
    return t(language, `asOf.why.${why}`, { day: day(why === "ended" ? fact.valid_until : fact.valid_from) });
  };
  return (
    <div data-testid="as-of-answer" aria-live="polite" className="flex flex-col gap-4">
      <p className="text-sm font-medium">
        {t(language, "asOf.on", { day: day(found.valid_at) })}
        {found.known_at ? ` · ${t(language, "asOf.knownBy", { day: day(found.known_at) })}` : ""}
      </p>
      {conflicts.length > 0 ? (
        <Section title={t(language, "asOf.conflicts")}>
          {conflicts.map((pair) => (
            <li key={`${pair.left.node_id}-${pair.right.node_id}`} className="rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2">
              <p className="flex items-center gap-1 text-destructive">
                <AlertTriangle className="h-4 w-4" aria-hidden="true" /> {t(language, `asOf.conflict.${pair.kind}`)}
              </p>
              {[pair.left, pair.right].map((fact) => (
                <div key={fact.node_id} className="mt-2">
                  <p>{fact.summary || fact.title}</p>
                  <p className="text-xs text-muted-foreground">{fact.title} · {held(fact)}</p>
                </div>
              ))}
            </li>
          ))}
        </Section>
      ) : null}
      {direct.length > 0 ? (
        <Section title={t(language, "asOf.direct")}>
          {direct.map((fact) => <FactLine key={fact.node_id} fact={fact} note={held(fact)} />)}
        </Section>
      ) : <p className="text-sm text-muted-foreground">{t(language, "asOf.none")}</p>}
      {paths.length > 0 ? (
        <Section title={t(language, "asOf.paths")}>
          {paths.map((path) => (
            <li key={path.facts.map((fact) => fact.node_id).join()}>{path.facts.map((fact) => fact.title).join(" → ")}</li>
          ))}
        </Section>
      ) : null}
      {left_out.length > 0 ? (
        <Section title={t(language, "asOf.leftOut")}>
          {left_out.map((left) => <FactLine key={left.fact.node_id} fact={left.fact} note={why(left)} />)}
        </Section>
      ) : null}
      {learned_later.length > 0 ? (
        <Section title={t(language, "asOf.later")}>
          {learned_later.map((fact) => <FactLine key={fact.node_id} fact={fact} note={recorded(fact)} />)}
        </Section>
      ) : null}
    </div>
  );
}

export function AsOfPanel({ language }: { language: Language }) {
  const [input, setInput] = React.useState({ question: "", valid_at: "", known_at: "" });
  const ask = useMutation({ mutationFn: asOfApi.ask });
  const result = ask.data;
  const fields = [
    ["question", "asOf.question", "asOf.questionPlaceholder"],
    ["valid_at", "asOf.validAt", "asOf.dayPlaceholder"],
    ["known_at", "asOf.knownAt", "asOf.dayPlaceholder"],
  ] as const;
  return (
    <Card data-testid="as-of-panel">
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><CalendarClock className="h-4 w-4" aria-hidden="true" /> {t(language, "asOf.title")}</CardTitle>
        <CardDescription>{t(language, "asOf.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        <form className="flex flex-col gap-3" onSubmit={(event) => { event.preventDefault(); ask.mutate(input); }}>
          {fields.map(([name, label, placeholder]) => (
            <label key={name} className="flex flex-col gap-1 text-xs text-muted-foreground">
              {t(language, label)}
              <Input value={input[name]} placeholder={t(language, placeholder)}
                onChange={(event) => setInput({ ...input, [name]: event.target.value })} />
            </label>
          ))}
          <Button type="submit" className="self-start" disabled={ask.isPending || !input.question.trim()}>{t(language, "asOf.ask")}</Button>
        </form>
        {result && !result.ok ? <p role="alert" className="text-sm text-destructive">{result.error || t(language, "asOf.failed")}</p> : null}
        {result?.ok && result.data ? <Answer found={result.data} language={language} /> : null}
      </CardContent>
    </Card>
  );
}
