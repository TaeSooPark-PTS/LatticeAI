import * as React from "react";
import { useMutation } from "@tanstack/react-query";
import { Plus, Search, X } from "lucide-react";

import type { ApiResult } from "@/api/base";
import { latticeApi } from "@/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import "@/i18n/decisions";
import { asArray } from "@/lib/utils";
import { useAppStore } from "@/store/appStore";

export const selectClass = "h-10 w-full rounded-md border border-input bg-background/70 px-3 text-sm";

export type Picked = { node_id: string; title: string };

export function useLanguage() {
  return useAppStore((state) => state.language);
}

export function lines(text: string): string[] {
  return text.split("\n").map((line) => line.trim()).filter(Boolean);
}

export function amount(value: string, unit: string) {
  return `${value.replace(/^-?\d+/, (whole) => whole.replace(/\B(?=(\d{3})+$)/g, ","))} ${unit}`.trim();
}

export function problemOf(result: ApiResult<unknown> | undefined, fallback: string): string {
  return result && !result.ok ? result.error || fallback : "";
}

export function Problem({ text }: { text: string }) {
  return text ? <p role="alert" className="text-sm text-destructive">{text}</p> : null;
}

export function Field({ label, children }: { label: string; children: (id: string) => React.ReactNode }) {
  const id = React.useId();
  return (
    <div className="flex min-w-48 flex-1 flex-col gap-1">
      <label htmlFor={id} className="text-xs text-muted-foreground">{label}</label>
      {children(id)}
    </div>
  );
}

function pickedFrom(data: unknown): Picked[] {
  return asArray<Record<string, unknown>>((data as Record<string, unknown> | undefined)?.matches).flatMap((match) => {
    const id = match.node_id || match.id;
    return id ? [{ node_id: String(id), title: String(match.title || id) }] : [];
  });
}

export function KnowledgePicker({ label, value, onChange }: {
  label: string;
  value: Picked[];
  onChange: (next: Picked[]) => void;
}) {
  const language = useLanguage();
  const [query, setQuery] = React.useState("");
  const search = useMutation({ mutationFn: (text: string) => latticeApi.hybridSearch(text) });
  const chosen = new Set(value.map((item) => item.node_id));
  const found = pickedFrom(search.data?.data).filter((item) => !chosen.has(item.node_id)).slice(0, 8);
  const find = () => search.mutate(query.trim());
  return (
    <div role="group" aria-label={label} className="flex flex-col gap-2">
      <span className="text-xs text-muted-foreground">{label}</span>
      <div className="flex gap-2">
        <Input
          aria-label={`${label}: ${t(language, "decisions.pick.search")}`}
          placeholder={t(language, "decisions.pick.search")}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter") return;
            event.preventDefault();
            if (query.trim()) find();
          }}
        />
        <Button type="button" variant="outline" aria-label={`${label}: ${t(language, "decisions.pick.find")}`} disabled={!query.trim() || search.isPending} onClick={find}>
          <Search className="h-4 w-4" /> {t(language, "decisions.pick.find")}
        </Button>
      </div>
      <Problem text={problemOf(search.data, t(language, "decisions.failed"))} />
      {search.data?.ok && found.length === 0 ? <p className="text-xs text-muted-foreground">{t(language, "decisions.pick.none")}</p> : null}
      <ul className="flex flex-wrap gap-2">
        {value.map((item) => (
          <li key={item.node_id}>
            <Button type="button" size="sm" aria-label={t(language, "decisions.pick.remove", { title: item.title })}
              onClick={() => onChange(value.filter((other) => other.node_id !== item.node_id))}>
              {item.title} <X className="h-3 w-3" />
            </Button>
          </li>
        ))}
        {found.map((item) => (
          <li key={item.node_id}>
            <Button type="button" size="sm" variant="outline" aria-label={t(language, "decisions.pick.add", { title: item.title })}
              onClick={() => onChange([...value, item])}>
              <Plus className="h-3 w-3" /> {item.title}
            </Button>
          </li>
        ))}
      </ul>
    </div>
  );
}
