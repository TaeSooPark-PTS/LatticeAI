import * as React from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import { t } from "@/i18n";
import "@/i18n/devices";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/store/appStore";

export const DEVICES = ["devices"];

export type Act = <T>(work: Promise<ApiResult<T>>) => Promise<T | null>;

export function useAct(): { act: Act; error: string } {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const [error, setError] = React.useState("");
  const act: Act = async (work) => {
    const done = await work;
    setError(done.ok ? "" : done.error || t(language, "devices.error.storage"));
    await client.invalidateQueries({ queryKey: DEVICES });
    return done.ok ? done.data : null;
  };
  return { act, error };
}

export function Problem({ text }: { text: string }) {
  return text ? <p role="alert" className="text-sm text-destructive">{text}</p> : null;
}

export function Section({ title, hint, children }: { title: string; hint?: string; children: React.ReactNode }) {
  const id = React.useId();
  return (
    <section aria-labelledby={id} className="flex flex-col gap-3 border-t border-border pt-4 first:border-0 first:pt-0">
      <div>
        <h3 id={id} className="font-medium">{title}</h3>
        {hint ? <p className="text-sm text-muted-foreground">{hint}</p> : null}
      </div>
      {children}
    </section>
  );
}

export function Field({ label, children }: { label: string; children: (id: string) => React.ReactNode }) {
  const id = React.useId();
  return (
    <div className="flex min-w-40 flex-1 flex-col gap-1">
      <label htmlFor={id} className="text-xs text-muted-foreground">{label}</label>
      {children(id)}
    </div>
  );
}

export function AskFirst({ label, question, onAgree }: { label: string; question: string; onAgree: () => void }) {
  const language = useAppStore((state) => state.language);
  const [asking, setAsking] = React.useState(false);
  if (!asking) return <Button size="sm" variant="ghost" onClick={() => setAsking(true)}>{label}</Button>;
  return (
    <div role="group" aria-label={question} className="flex basis-full flex-col gap-2 rounded-md border border-destructive/40 p-3 text-sm">
      <p>{question}</p>
      <div className="flex gap-2">
        <Button size="sm" variant="destructive" onClick={() => { setAsking(false); onAgree(); }}>{label}</Button>
        <Button size="sm" variant="outline" onClick={() => setAsking(false)}>{t(language, "devices.cancel")}</Button>
      </div>
    </div>
  );
}

export function when(seconds: number, language: string): string {
  return new Date(seconds * 1000).toLocaleString(language, { dateStyle: "medium", timeStyle: "short" });
}
