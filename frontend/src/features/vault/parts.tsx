import * as React from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import { Button } from "@/components/ui/button";
import { type Language, t } from "@/i18n";
import "@/i18n/safe";
import { useAppStore } from "@/store/appStore";

export const LOCK = ["safe-lock"];
export const KEYS = ["safe-keys"];
export const BACKUPS = ["safe-backups"];
export const ERASURES = ["safe-erasures"];

export function when(language: Language, at: string): string {
  const time = new Date(at);
  return Number.isNaN(time.getTime()) ? at : time.toLocaleString(language, { dateStyle: "medium", timeStyle: "short" });
}

export function useActing() {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const [problem, setProblem] = React.useState("");
  const [busy, setBusy] = React.useState(false);
  const act = async <T,>(work: () => Promise<ApiResult<T>>): Promise<T | null> => {
    setBusy(true);
    setProblem("");
    const done = await work();
    setBusy(false);
    setProblem(done.ok ? "" : t(language, "safe.failed", { error: done.error ?? "" }));
    await Promise.all([LOCK, KEYS, BACKUPS, ERASURES].map((queryKey) => client.invalidateQueries({ queryKey })));
    return done.ok ? done.data : null;
  };
  return { act, busy, problem, setProblem, language };
}

export type Acting = ReturnType<typeof useActing>;

export function Problem({ text }: { text: string | null | undefined }) {
  return text ? <p role="alert" className="whitespace-pre-wrap break-words text-sm text-destructive">{text}</p> : null;
}

export function Quiet({ children }: { children: React.ReactNode }) {
  return <p className="text-sm text-muted-foreground">{children}</p>;
}

export function Part({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="flex flex-col gap-3 border-t border-border pt-4">
      <h3 className="font-medium">{title}</h3>
      {children}
    </section>
  );
}

export function Confirm({ label, name, warning, go, busy, onGo }: { label: string; name?: string; warning: string; go: string; busy: boolean; onGo: () => unknown }) {
  const language = useAppStore((state) => state.language);
  const [asking, setAsking] = React.useState(false);
  if (!asking) return <Button type="button" size="sm" variant="outline" className="self-start" aria-label={name} disabled={busy} onClick={() => setAsking(true)}>{label}</Button>;
  return (
    <div role="group" aria-label={name ?? label} className="flex flex-col gap-2 rounded-md border border-border p-3">
      <p className="text-sm">{warning}</p>
      <div className="flex flex-wrap gap-2">
        <Button type="button" size="sm" variant="destructive" disabled={busy} onClick={() => { setAsking(false); void onGo(); }}>{go}</Button>
        <Button type="button" size="sm" variant="ghost" onClick={() => setAsking(false)}>{t(language, "safe.cancel")}</Button>
      </div>
    </div>
  );
}

export function RecoveryCode({ code, onKept }: { code: string; onKept: () => void }) {
  const language = useAppStore((state) => state.language);
  const [isKept, setKept] = React.useState(false);
  return (
    <div role="alert" className="flex flex-col gap-3 rounded-md border border-primary p-4">
      <p className="font-medium">{t(language, "safe.code.title")}</p>
      <code className="select-all break-words rounded bg-muted px-3 py-2 text-base tracking-wide">{code}</code>
      <Quiet>{t(language, "safe.code.why")}</Quiet>
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={isKept} onChange={() => setKept(!isKept)} />
        {t(language, "safe.code.kept")}
      </label>
      <Button type="button" size="sm" className="self-start" disabled={!isKept} onClick={onKept}>{t(language, "safe.code.done")}</Button>
    </div>
  );
}
