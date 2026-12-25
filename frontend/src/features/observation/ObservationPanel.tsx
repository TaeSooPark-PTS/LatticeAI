import * as React from "react";
import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import { observationApi, type ObservationChange, type ObservationOverview, type ObservationSource } from "@/api/observation";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { type Language, t } from "@/i18n";
import "@/i18n/observation";
import { useAppStore } from "@/store/appStore";

const SEEN = ["observation"];
const REFRESH_MS = 10_000;
const SOURCES: ObservationSource[] = ["screen", "clipboard", "terminal", "browser"];
const HOOK = 'eval "$(ltcai stream hook zsh)"';

function missing(source: ObservationSource, seen: ObservationOverview, language: Language): string {
  if (source === "clipboard" && seen.clipboard !== "ready") return t(language, `observation.clipboard.${seen.clipboard}`);
  const needed = source === "screen" ? (["accessibility", "screen_recording"] as const) : source === "browser" ? (["accessibility"] as const) : [];
  const names = needed.filter((name) => seen[name] !== "granted").map((name) => t(language, `observation.permission.${name}`));
  return names.length ? t(language, "observation.need.permission", { names: names.join(", ") }) : "";
}

type Change = (change: ObservationChange) => Promise<boolean>;

function Source({ source, seen, change }: { source: ObservationSource; seen: ObservationOverview; change: Change }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const on = seen.settings[source];
  const last = seen.last[source];
  const lacks = missing(source, seen, language);
  return (
    <li className="flex items-start gap-3">
      <input id={id} type="checkbox" className="mt-1" checked={on} aria-describedby={`${id}-about`} onChange={() => void change({ [source]: !on })} />
      <div className="flex min-w-0 flex-col gap-1">
        <label htmlFor={id} className="font-medium">{t(language, `observation.source.${source}`)}</label>
        <p id={`${id}-about`} className="text-sm text-muted-foreground">{t(language, `observation.about.${source}`)}</p>
        {source === "terminal" && on ? <code className="overflow-x-auto rounded bg-muted px-2 py-1 text-xs">{HOOK}</code> : null}
        {on && lacks ? <p className="text-sm text-destructive">{lacks}</p> : null}
        {on && last ? <p role="status" className="text-xs text-muted-foreground">{t(language, `observation.last.${last}`)}</p> : null}
      </div>
    </li>
  );
}

function InChat({ on, change }: { on: boolean; change: Change }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  return (
    <div className="flex items-start gap-3 border-t border-border pt-4">
      <input id={id} type="checkbox" className="mt-1" checked={on} aria-describedby={`${id}-about`} onChange={() => void change({ chat: !on })} />
      <div className="flex min-w-0 flex-col gap-1">
        <label htmlFor={id} className="font-medium">{t(language, "observation.chat")}</label>
        <p id={`${id}-about`} className="text-sm text-muted-foreground">{t(language, "observation.about.chat")}</p>
      </div>
    </div>
  );
}

function Details({ seen, change }: { seen: ObservationOverview; change: Change }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const [hours, setHours] = React.useState(String(seen.settings.hours));
  const [excluded, setExcluded] = React.useState(seen.settings.excluded.join("\n"));
  const wanted = Number(hours);
  const isValid = Number.isInteger(wanted) && wanted >= 1 && wanted <= 24;
  return (
    <form className="flex flex-col gap-3 border-t border-border pt-4" onSubmit={(event) => { event.preventDefault(); void change({ hours: wanted, excluded: excluded.split("\n") }); }}>
      <label htmlFor={`${id}-hours`} className="text-sm">{t(language, "observation.hours")}</label>
      <Input id={`${id}-hours`} type="number" min={1} max={24} className="w-24" value={hours} onChange={(event) => setHours(event.target.value)} />
      <label htmlFor={`${id}-excluded`} className="text-sm">{t(language, "observation.excluded")}</label>
      <Textarea id={`${id}-excluded`} rows={3} value={excluded} onChange={(event) => setExcluded(event.target.value)} />
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={seen.settings.consolidate} onChange={() => void change({ consolidate: !seen.settings.consolidate })} />
        {t(language, "observation.consolidate")}
      </label>
      <Button type="submit" size="sm" variant="outline" className="self-start" disabled={!isValid}>{t(language, "observation.save")}</Button>
    </form>
  );
}

function Items({ act }: { act: <T>(work: Promise<ApiResult<T>>) => Promise<boolean> }) {
  const language = useAppStore((state) => state.language);
  const [query, setQuery] = React.useState("");
  const wanted = React.useDeferredValue(query.trim());
  const found = useQuery({ queryKey: [...SEEN, "items", wanted], queryFn: () => observationApi.items(wanted), refetchInterval: REFRESH_MS, placeholderData: keepPreviousData });
  const items = found.data?.data.items ?? [];
  return (
    <section className="flex flex-col gap-3 border-t border-border pt-4">
      <h3 className="font-medium">{t(language, "observation.items")}</h3>
      <Input type="search" aria-label={t(language, "observation.search")} placeholder={t(language, "observation.search")} value={query} onChange={(event) => setQuery(event.target.value)} />
      {items.length ? (
        <>
          <ul className="flex flex-col gap-2">
            {items.map((item) => (
              <li key={item.id} className="flex items-start justify-between gap-3 text-sm">
                <div className="min-w-0">
                  <p className="line-clamp-3 whitespace-pre-wrap break-words">{item.text}</p>
                  <p className="text-xs text-muted-foreground">
                    {[t(language, `observation.source.${item.source}`), item.app, t(language, "observation.until", { time: new Date(item.expires_ms).toLocaleString(language, { dateStyle: "medium", timeStyle: "short" }) })].filter(Boolean).join(" · ")}
                  </p>
                </div>
                <Button size="sm" variant="ghost" aria-label={t(language, "observation.forget", { text: item.text.slice(0, 60) })} onClick={() => void act(observationApi.forget(item.id))}>×</Button>
              </li>
            ))}
          </ul>
          {wanted ? null : <Button size="sm" variant="outline" className="self-start" onClick={() => void act(observationApi.clear())}>{t(language, "observation.clear")}</Button>}
        </>
      ) : <p className="text-sm text-muted-foreground">{t(language, "observation.empty")}</p>}
    </section>
  );
}

export default function ObservationPanel() {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const [failed, setFailed] = React.useState(false);
  const overview = useQuery({ queryKey: SEEN, queryFn: observationApi.overview, refetchInterval: REFRESH_MS });
  const act = async <T,>(work: Promise<ApiResult<T>>) => {
    const { ok } = await work;
    setFailed(!ok);
    await client.invalidateQueries({ queryKey: SEEN });
    return ok;
  };
  const change: Change = (wanted) => act(observationApi.change(wanted));
  if (!overview.data) return <p role="status" className="text-sm text-muted-foreground">{t(language, "observation.loading")}</p>;
  const problem = <p role="alert" className="text-sm text-destructive">{t(language, "observation.failed")}</p>;
  if (!overview.data.ok) return problem;
  const seen = overview.data.data;
  return (
    <div className="flex flex-col gap-4">
      {failed ? problem : null}
      <p className="text-sm text-muted-foreground">{t(language, "observation.privacy")}</p>
      <ul className="flex flex-col gap-4">
        {SOURCES.map((source) => <Source key={source} source={source} seen={seen} change={change} />)}
      </ul>
      <InChat on={seen.settings.chat} change={change} />
      <Details seen={seen} change={change} />
      <Items act={act} />
    </div>
  );
}
