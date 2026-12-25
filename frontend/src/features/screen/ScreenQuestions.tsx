import * as React from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { ScanSearch } from "lucide-react";
import { screenApi, type ScreenAnswer, type ScreenEvidence } from "@/api/screen";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Textarea } from "@/components/ui/textarea";
import { t, type Language } from "@/i18n";
import "@/i18n/screen";
import { refusal } from "./refusal";

const MINUTES = [0, 10, 60, 1440];
const DAY = 1440;

function clock(language: Language, at: number): string {
  return new Date(at).toLocaleTimeString(language, { hour: "numeric", minute: "2-digit" });
}

function Evidence({ language, evidence }: { language: Language; evidence: ScreenEvidence[] }) {
  const point = useMutation({ mutationFn: ({ app, text }: ScreenEvidence) => screenApi.pointOut(app, [text]) });
  return (
    <section className="space-y-2">
      <h3 className="text-sm font-medium">{t(language, "screen.ask.evidence")}</h3>
      <ul className="flex flex-col gap-2">
        {evidence.map((one) => (
          <li key={one.number} className="flex items-start justify-between gap-3 rounded-lg border border-border p-2 text-sm">
            <div className="min-w-0">
              <p className="line-clamp-3 whitespace-pre-wrap break-words">[{one.number}] {one.text}</p>
              <p className="text-xs text-muted-foreground">{one.app} · {one.last_ms === null ? t(language, "screen.ask.now") : clock(language, one.last_ms)}{one.pictured ? ` · ${t(language, "screen.ask.pictured")}` : ""}</p>
            </div>
            {one.place ? <Button size="sm" variant="ghost" type="button" aria-label={`${t(language, "screen.ask.point")}: ${one.text.slice(0, 60)}`} disabled={point.isPending} onClick={() => point.mutate(one)}>{t(language, "screen.ask.point")}</Button> : null}
          </li>
        ))}
      </ul>
      {point.isPending ? <p role="status" className="text-sm">{t(language, "screen.ask.pointing", { app: point.variables.app })}</p> : null}
      {point.data && !point.data.ok ? <p role="alert" className="text-sm text-destructive">{refusal(language, point.data)}</p> : null}
    </section>
  );
}

function Answer({ language, answer }: { language: Language; answer: ScreenAnswer }) {
  return (
    <div className="space-y-3 border-t border-border pt-3">
      {answer.app ? <p className="text-xs text-muted-foreground">{t(language, "screen.ask.from", { app: [answer.app, answer.title].filter(Boolean).join(" · ") })}</p> : null}
      <p role="status" className="whitespace-pre-wrap break-words text-sm">{answer.answer}</p>
      {answer.evidence.length ? <Evidence language={language} evidence={answer.evidence} /> : null}
      {answer.picture && answer.picture !== "read" ? <p className="text-xs text-muted-foreground">{t(language, answer.picture === "missing" ? "screen.ask.noEye" : "screen.ask.eyeBusy")}</p> : null}
      {answer.left_out ? <p className="text-xs text-muted-foreground">{t(language, "screen.ask.leftOut", { count: answer.left_out })}</p> : null}
      {answer.hidden ? <p className="text-xs text-muted-foreground">{t(language, "screen.ask.hidden", { count: answer.hidden })}</p> : null}
    </div>
  );
}

function Earlier({ language, minutes }: { language: Language; minutes: number }) {
  const line = useQuery({ queryKey: ["screenTimeline", minutes], queryFn: () => screenApi.timeline(minutes) });
  if (!line.data) return null;
  if (!line.data.ok) return <p role="alert" className="text-sm text-destructive">{refusal(language, line.data)}</p>;
  const { items, noticing } = line.data.data;
  if (!items.length) return <p role="status" className="text-sm text-muted-foreground">{t(language, noticing ? "screen.timeline.empty" : "screen.timeline.off")}</p>;
  return (
    <ol className="flex max-h-80 flex-col gap-2 overflow-y-auto text-sm" tabIndex={0} aria-label={t(language, "screen.timeline.list")}>
      {items.map((item) => (
        <li key={`${item.first_ms}-${item.app}-${item.text}`}>
          <p className="text-xs text-muted-foreground">{clock(language, item.first_ms)}{item.last_ms - item.first_ms >= 60_000 ? `~${clock(language, item.last_ms)}` : ""} · {item.app}</p>
          <p className="line-clamp-3 whitespace-pre-wrap break-words">{item.text}</p>
        </li>
      ))}
    </ol>
  );
}

export function ScreenQuestions({ language }: { language: Language }) {
  const id = React.useId();
  const [question, setQuestion] = React.useState("");
  const [look, setLook] = React.useState(true);
  const [minutes, setMinutes] = React.useState(0);
  const [past, setPast] = React.useState(false);
  const ask = useMutation({ mutationFn: () => screenApi.ask(question.trim(), look, minutes) });
  return (
    <Card data-testid="screen-questions">
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><ScanSearch className="h-4 w-4" /> {t(language, "screen.ask.title")}</CardTitle>
        <CardDescription>{t(language, "screen.ask.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <form className="flex flex-col gap-3" onSubmit={(event) => { event.preventDefault(); ask.mutate(); }}>
          <label htmlFor={id} className="text-sm">{t(language, "screen.ask.question")}</label>
          <Textarea id={id} rows={2} maxLength={2000} value={question} onChange={(event) => setQuestion(event.target.value)} />
          <div className="flex flex-wrap items-center gap-4 text-sm">
            <label className="flex items-center gap-2"><input type="checkbox" checked={look} onChange={() => setLook(!look)} />{t(language, "screen.ask.look")}</label>
            <label className="flex items-center gap-2">
              {t(language, "screen.ask.minutes")}
              <select className="rounded border border-border bg-background px-2 py-1" value={minutes} onChange={(event) => setMinutes(Number(event.target.value))}>
                {MINUTES.map((span) => <option key={span} value={span}>{t(language, `screen.ask.minutes.${span}`)}</option>)}
              </select>
            </label>
          </div>
          <div className="flex gap-2">
            <Button size="sm" type="submit" disabled={!question.trim() || (!look && !minutes) || ask.isPending}>{t(language, "screen.ask.send")}</Button>
            <Button size="sm" variant="ghost" type="button" aria-expanded={past} onClick={() => setPast(!past)}>{t(language, past ? "screen.timeline.hide" : "screen.timeline.show")}</Button>
          </div>
        </form>
        {past ? <Earlier language={language} minutes={minutes || DAY} /> : null}
        {ask.isPending ? <p role="status" className="text-sm">{t(language, look ? "screen.ask.waiting" : "screen.ask.thinking")}</p> : null}
        {!ask.isPending && ask.data ? ask.data.ok ? <Answer language={language} answer={ask.data.data} /> : <p role="alert" className="text-sm text-destructive">{refusal(language, ask.data)}</p> : null}
      </CardContent>
    </Card>
  );
}
