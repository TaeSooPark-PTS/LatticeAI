import { useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { latticeApi, type ApiResult, type ArchiveImportMode } from "@/api/client";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { isRecord } from "@/lib/utils";

export function useArchiveImport() {
  const qc = useQueryClient();
  const busy = useRef(false);
  const [pending, setPending] = useState(false);
  async function submit(path: string, passphrase: string, mode: ArchiveImportMode, dryRun: boolean) {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    try {
      const result = await latticeApi.brainArchiveImport({ path, passphrase, mode, dry_run: dryRun, confirm: mode === "replace" && !dryRun });
      if (result.ok && !dryRun) {
        await Promise.all(["brainStorage", "backupHealth", "portability", "graph", "collections"].map((key) => qc.invalidateQueries({ queryKey: [key] })));
      }
      return result;
    } finally {
      busy.current = false;
      setPending(false);
    }
  }
  return { pending, submit };
}

type Props = {
  path: string;
  passphrase: string;
  language: Language;
  namespace: "care" | "system.archive";
  operation: ReturnType<typeof useArchiveImport>;
};

export function ArchiveImportControls(props: Props) {
  const [mode, setMode] = useState<ArchiveImportMode>("merge");
  const { path, passphrase } = props;
  const [input, setInput] = useState({ path, passphrase, version: 0 });
  if (path !== input.path || passphrase !== input.passphrase) {
    setInput({ path, passphrase, version: input.version + 1 });
  }
  return <ArchiveImportForm key={`${input.version}:${mode}`} {...props} mode={mode} setMode={setMode} />;
}

function ArchiveImportForm({ path, passphrase, language, namespace, operation, mode, setMode }: Props & { mode: ArchiveImportMode; setMode: (mode: ArchiveImportMode) => void }) {
  const [previewed, setPreviewed] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [result, setResult] = useState<ApiResult>();
  const label = (key: string) => t(language, `${namespace}.${key}`);
  const enabled = Boolean(path.trim() && passphrase.trim()) && !operation.pending;
  const data = isRecord(result?.data) ? result.data : {};
  const preview = isRecord(data.preview) ? data.preview : data;
  const conflicts = isRecord(preview.merge) ? preview.merge.conflicts : undefined;
  async function run(dryRun: boolean) {
    setPreviewed(false);
    setConfirmed(false);
    setResult(undefined);
    try {
      const next = await operation.submit(path.trim(), passphrase, mode, dryRun);
      setResult(next);
      if (dryRun && next?.ok) {
        const preview = next.data;
        if (isRecord(preview) && preview.verified === true && preview.dry_run === true && preview.mode === mode) {
          setPreviewed(true);
        } else {
          setResult({ ...next, ok: false });
        }
      }
    } catch {
      setResult({ ok: false, status: 0, source: "unavailable", data: null });
    }
  }
  return (
    <div className="flex flex-col gap-2">
      <label className="flex flex-wrap items-center gap-2 text-sm">
        {label("importMode")}
        <select value={mode} disabled={operation.pending} onChange={(event) => setMode(event.target.value === "replace" ? "replace" : "merge")}>
          <option value="merge">{label("importMerge")}</option>
          <option value="replace">{label("importReplace")}</option>
        </select>
      </label>
      {mode === "replace" && previewed ? (
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={confirmed} onChange={(event) => setConfirmed(event.target.checked)} />
          {label("importConfirmReplace")}
        </label>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button variant="outline" disabled={!enabled} onClick={() => void run(true)}>{label("importPreview")}</Button>
        <Button variant={mode === "replace" ? "destructive" : "outline"} disabled={!enabled || (mode === "replace" && !(previewed && confirmed))} onClick={() => void run(false)}>{label("importApply")}</Button>
      </div>
      <p role="status" className={result?.ok ? "text-sm" : "sr-only"}>
        {result?.ok ? `${label(previewed ? "importPreviewReady" : "importApplied")}${typeof conflicts === "number" ? ` · ${label("importConflicts")} ${conflicts}` : ""}` : ""}
      </p>
      <p role="alert" className={result && !result.ok ? "text-sm text-destructive" : "sr-only"}>
        {result && !result.ok ? result.error || t(language, "ui.requestUnavailable") : ""}
      </p>
    </div>
  );
}
