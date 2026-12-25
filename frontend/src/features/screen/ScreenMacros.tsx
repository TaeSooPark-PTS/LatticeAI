import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { MousePointerClick } from "lucide-react";
import type { ApiResult } from "@/api/base";
import { screenApi, type KeptMacro, type MacroReport, type ScreenStep } from "@/api/screen";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";
import "@/i18n/screen";
import { refusal } from "./refusal";
import { useScreenState } from "./ScreenLight";

const MACROS = ["screenMacros"];

function told(language: Language, { act, target }: ScreenStep): string {
  const text = act.kind === "write" ? act.text : act.kind === "keys" ? act.chord.join("+") : "";
  return t(language, `screen.act.${act.kind}`, { label: target.label, text });
}

function Outcome({ language, report, count }: { language: Language; report: MacroReport; count: number }) {
  if (report.finished) return <p role="status" className="text-sm">{t(language, "screen.macros.finished", { count })}</p>;
  return <p role="alert" className="text-sm text-destructive">{t(language, "screen.macros.stopped", { done: report.steps.length, count, reason: report.stopped ?? "" })}</p>;
}

function Macro({ language, kept }: { language: Language; kept: KeptMacro }) {
  const client = useQueryClient();
  const id = React.useId();
  const { name, parameters = [], steps } = kept.macro;
  const [values, setValues] = React.useState<Record<string, string>>({});
  const [sure, setSure] = React.useState(false);
  const again = () => client.invalidateQueries({ queryKey: MACROS });
  const run = useMutation({ mutationFn: () => screenApi.run(kept.id, values), onSettled: again });
  const forget = useMutation({ mutationFn: () => screenApi.forget(kept.id), onSettled: again });
  const refused = [run.data, forget.data].find((result) => result && !result.ok);
  const isReady = parameters.every((parameter) => values[parameter]?.trim());
  return (
    <li className="space-y-2 rounded-xl border border-border bg-card p-3">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <p className="min-w-0 flex-1 break-words text-sm font-semibold">{name}</p>
        {kept.finished === null ? null : <Badge variant={kept.finished ? "success" : "muted"} className="text-[10px]">{t(language, `screen.macros.last.${kept.finished}`)}</Badge>}
      </div>
      <details className="text-xs">
        <summary className="cursor-pointer text-muted-foreground">{t(language, "screen.macros.steps", { count: steps.length })}</summary>
        <ol className="list-decimal space-y-1 pl-5 pt-2">
          {steps.map((step, at) => <li key={at} className="break-words">{told(language, step)}</li>)}
        </ol>
      </details>
      <form className="flex flex-col gap-2" onSubmit={(event) => { event.preventDefault(); run.mutate(); }}>
        {parameters.map((parameter) => (
          <div key={parameter} className="flex flex-col gap-1">
            <label htmlFor={`${id}-${parameter}`} className="text-xs">{parameter}</label>
            <Input id={`${id}-${parameter}`} value={values[parameter] ?? ""} onChange={(event) => setValues({ ...values, [parameter]: event.target.value })} />
          </div>
        ))}
        <div className="flex gap-2">
          <Button size="sm" variant="outline" type="submit" aria-label={t(language, "screen.macros.runNamed", { name })} disabled={!isReady || run.isPending}>{t(language, "screen.macros.run")}</Button>
          <Button size="sm" variant="ghost" type="button" aria-label={sure ? undefined : t(language, "screen.macros.deleteNamed", { name })} disabled={run.isPending || forget.isPending} onBlur={() => setSure(false)} onClick={() => (sure ? forget.mutate() : setSure(true))}>
            {t(language, sure ? "screen.macros.deleteSure" : "screen.macros.delete")}
          </Button>
        </div>
      </form>
      {run.isPending ? <p role="status" className="text-sm">{t(language, "screen.macros.running", { app: steps[0]?.target.app ?? "" })}</p> : null}
      {!run.isPending && run.data?.ok ? <Outcome language={language} report={run.data.data} count={steps.length} /> : null}
      {refused ? <p role="alert" className="text-sm text-destructive">{refusal(language, refused)}</p> : null}
    </li>
  );
}

function Recorder({ language }: { language: Language }) {
  const client = useQueryClient();
  const id = React.useId();
  const under = useScreenState()?.recording_of ?? null;
  const [name, setName] = React.useState("");
  const [trouble, setTrouble] = React.useState<string | null>(null);
  const [skipped, setSkipped] = React.useState(0);
  const act = async <T,>(work: Promise<ApiResult<T>>, then?: (data: T) => void) => {
    const result = await work;
    setTrouble(result.ok ? null : refusal(language, result));
    if (!result.ok) return;
    then?.(result.data);
    await client.invalidateQueries({ queryKey: MACROS });
  };
  return (
    <div className="space-y-2">
      {under ? (
        <>
          <p role="status" className="text-sm">{t(language, "screen.macros.recording", { name: under.name, steps: under.steps })}</p>
          <div className="flex gap-2">
            <Button size="sm" type="button" disabled={!under.steps} onClick={() => void act(screenApi.finish(), (done) => { setSkipped(done.skipped.length); setName(""); })}>{t(language, "screen.macros.finish")}</Button>
            <Button size="sm" variant="ghost" type="button" onClick={() => void act(screenApi.cancel())}>{t(language, "screen.macros.cancel")}</Button>
          </div>
        </>
      ) : (
        <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); setSkipped(0); void act(screenApi.record(name.trim())); }}>
          <div className="flex min-w-0 flex-1 flex-col gap-1">
            <label htmlFor={id} className="text-sm">{t(language, "screen.macros.name")}</label>
            <Input id={id} maxLength={80} value={name} onChange={(event) => setName(event.target.value)} />
          </div>
          <Button size="sm" variant="outline" type="submit" disabled={!name.trim()}>{t(language, "screen.macros.record")}</Button>
        </form>
      )}
      {skipped ? <p role="status" className="text-sm text-muted-foreground">{t(language, "screen.macros.skipped", { count: skipped })}</p> : null}
      {trouble ? <p role="alert" className="text-sm text-destructive">{trouble}</p> : null}
    </div>
  );
}

/** Records what the AI does on the screen and runs it again with other values. */
export function ScreenMacros({ language }: { language: Language }) {
  const macros = useQuery({ queryKey: MACROS, queryFn: screenApi.macros });
  const refused = macros.data && !macros.data.ok ? macros.data : null;
  const kept = macros.data?.data?.macros ?? [];
  return (
    <Card data-testid="screen-macros">
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><MousePointerClick className="h-4 w-4" /> {t(language, "screen.macros.title")}</CardTitle>
        <CardDescription>{t(language, "screen.macros.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {refused ? <p role="alert" className="text-sm text-destructive">{refusal(language, refused)}</p> : (
          <>
            <Recorder language={language} />
            {kept.length ? <ul className="flex flex-col gap-3">{kept.map((one) => <Macro key={one.id} language={language} kept={one} />)}</ul> : <p className="text-sm text-muted-foreground">{t(language, "screen.macros.empty")}</p>}
          </>
        )}
      </CardContent>
    </Card>
  );
}
