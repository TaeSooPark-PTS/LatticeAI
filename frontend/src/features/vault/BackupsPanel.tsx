import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { selectFolder } from "@/api/base";
import { vaultApi, type VaultBackup, type VaultBackups } from "@/api/vault";
import { formatBytesCompact } from "@/api/actionable";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { type Acting, BACKUPS, Confirm, Part, Problem, Quiet, useActing, when } from "./parts";

const WORKING_MS = 1_000;
const RESTING_MS = 15_000;

type Place = { folder: string; code: string };

function Backup({ backup, acting, isIdle, from }: { backup: VaultBackup; acting: Acting; isIdle: boolean; from?: Place }) {
  const { act, busy, language } = acting;
  const at = when(language, backup.taken_at);
  const isBusy = busy || !isIdle;
  return (
    <li className="flex flex-wrap items-start justify-between gap-3 text-sm">
      <div>
        <p className="font-medium">{[at, backup.note].filter(Boolean).join(" · ")}</p>
        <p className="text-xs text-muted-foreground">{[t(language, `safe.backups.kind.${backup.kind}`), t(language, "safe.backups.size", { bytes: formatBytesCompact(backup.bytes), added: formatBytesCompact(backup.new_bytes) })].join(" · ")}</p>
      </div>
      <div className="flex flex-wrap items-start gap-2">
        <Confirm label={t(language, "safe.backups.restore")} name={t(language, "safe.backups.restore.name", { at })} warning={t(language, "safe.backups.restore.warning")} go={t(language, "safe.backups.restore")} busy={isBusy} onGo={() => act(() => vaultApi.restore({ snapshot: backup.id, ...from }))} />
        {from ? null : <Confirm label={t(language, "safe.backups.delete")} name={t(language, "safe.backups.delete.name", { at })} warning={t(language, "safe.backups.delete.warning")} go={t(language, "safe.backups.delete")} busy={isBusy} onGo={() => act(() => vaultApi.deleteBackup(backup.id))} />}
      </div>
    </li>
  );
}

function Folder({ seen, acting }: { seen: VaultBackups; acting: Acting }) {
  const { act, busy, language } = acting;
  const id = React.useId();
  const [folder, setFolder] = React.useState(seen.own_folder ? "" : (seen.folder ?? ""));
  return (
    <Part title={t(language, "safe.backups.where")}>
      <Quiet>{t(language, seen.own_folder ? "safe.backups.where.own" : "safe.backups.where.other", { folder: seen.folder ?? "" })}</Quiet>
      <form className="flex flex-col gap-2" onSubmit={(event) => { event.preventDefault(); void act(() => vaultApi.setBackups({ folder })); }}>
        <label htmlFor={id} className="text-sm">{t(language, "safe.backups.folder")}</label>
        <Input id={id} value={folder} onChange={(event) => setFolder(event.target.value)} />
        <div className="flex flex-wrap gap-2">
          <Button type="button" size="sm" variant="ghost" onClick={() => void selectFolder().then((chosen) => chosen && setFolder(chosen))}>{t(language, "safe.backups.choose")}</Button>
          <Button type="submit" size="sm" variant="outline" disabled={busy}>{t(language, "safe.save")}</Button>
        </div>
      </form>
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={seen.daily} disabled={busy} onChange={() => void act(() => vaultApi.setBackups({ daily: !seen.daily }))} />
        {t(language, "safe.backups.daily")}
      </label>
    </Part>
  );
}

function Elsewhere({ acting, isIdle }: { acting: Acting; isIdle: boolean }) {
  const { act, busy, language } = acting;
  const id = React.useId();
  const [place, setPlace] = React.useState<Place>({ folder: "", code: "" });
  const [found, setFound] = React.useState<{ place: Place; snapshots: VaultBackup[] } | null>(null);
  const look = async () => {
    const opened = await act(() => vaultApi.lookInto(place.folder, place.code));
    setFound(opened && { place, snapshots: opened.snapshots });
  };
  return (
    <Part title={t(language, "safe.backups.elsewhere")}>
      <Quiet>{t(language, "safe.backups.elsewhere.about")}</Quiet>
      <form className="flex flex-col gap-2" onSubmit={(event) => { event.preventDefault(); void look(); }}>
        <label htmlFor={`${id}-folder`} className="text-sm">{t(language, "safe.backups.elsewhere.folder")}</label>
        <Input id={`${id}-folder`} value={place.folder} onChange={(event) => setPlace({ ...place, folder: event.target.value })} />
        <label htmlFor={`${id}-code`} className="text-sm">{t(language, "safe.backups.elsewhere.code")}</label>
        <Input id={`${id}-code`} autoComplete="off" spellCheck={false} value={place.code} onChange={(event) => setPlace({ ...place, code: event.target.value })} />
        <Button type="submit" size="sm" variant="outline" className="self-start" disabled={busy || !place.folder.trim() || !place.code.trim()}>{t(language, "safe.backups.look")}</Button>
      </form>
      {found?.snapshots.length === 0 ? <Quiet>{t(language, "safe.backups.none")}</Quiet> : null}
      {found ? <ul className="flex flex-col gap-3">{found.snapshots.map((backup) => <Backup key={backup.id} backup={backup} acting={acting} isIdle={isIdle} from={found.place} />)}</ul> : null}
    </Part>
  );
}

function Outcome({ seen, acting }: { seen: VaultBackups; acting: Acting }) {
  const { act, busy, language } = acting;
  const { running, last, waiting, restored } = seen;
  const checked = last?.checked;
  const line = last && !last.problem && last.work ? t(language, `safe.backups.done.${last.work}`, { at: when(language, last.at), bytes: formatBytesCompact(last.new_bytes ?? 0) }) : "";
  return (
    <div className="flex flex-col gap-2 text-sm">
      {running?.work ? (
        <div role="status">
          <p>{t(language, `safe.backups.running.${running.work}`)}</p>
          <progress className="w-full" max={running.total || 1} value={running.done} aria-label={t(language, `safe.backups.running.${running.work}`)} />
        </div>
      ) : line ? <p role="status">{line}</p> : null}
      <Problem text={last?.problem && t(language, "safe.failed", { error: last.problem })} />
      {checked && !checked.whole ? <Problem text={t(language, "safe.backups.damaged", { count: checked.damaged_snapshots.length, pieces: checked.damaged_pieces })} /> : null}
      <Problem text={seen.problem && t(language, "safe.backups.problem", { error: seen.problem })} />
      {waiting ? (
        <div role="status" className="flex flex-col gap-2 rounded-md border border-primary p-3">
          <p>{t(language, "safe.backups.waiting", { at: when(language, waiting.taken_at) })}</p>
          <Button size="sm" variant="outline" className="self-start" disabled={busy} onClick={() => void act(vaultApi.callOffRestore)}>{t(language, "safe.backups.callOff")}</Button>
        </div>
      ) : null}
      {restored ? <Quiet>{t(language, "safe.backups.restored", { at: when(language, restored.at), taken: when(language, restored.taken_at) })}{restored.safety ? ` ${t(language, "safe.backups.safety")}` : ""}</Quiet> : null}
    </div>
  );
}

export default function BackupsPanel() {
  const acting = useActing();
  const { act, busy, language, problem } = acting;
  const id = React.useId();
  const [note, setNote] = React.useState("");
  const overview = useQuery({
    queryKey: BACKUPS,
    queryFn: vaultApi.backups,
    refetchInterval: (query) => (query.state.data?.data.running ? WORKING_MS : RESTING_MS),
  });
  if (!overview.data) return <p role="status" className="text-sm text-muted-foreground">{t(language, "safe.loading")}</p>;
  if (!overview.data.ok) return <Problem text={t(language, "safe.failed", { error: overview.data.error ?? "" })} />;
  const seen = overview.data.data;
  if (!seen.available) return <Quiet>{t(language, "safe.needsLock")}</Quiet>;
  const isIdle = !seen.running && !seen.waiting;
  return (
    <div className="flex flex-col gap-4">
      <Quiet>{t(language, "safe.backups.about")}</Quiet>
      <Problem text={problem} />
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); void act(() => vaultApi.takeBackup(note)).then((done) => done && setNote("")); }}>
        <div className="flex flex-col gap-1">
          <label htmlFor={id} className="text-sm">{t(language, "safe.backups.note")}</label>
          <Input id={id} value={note} onChange={(event) => setNote(event.target.value)} />
        </div>
        <Button type="submit" disabled={busy || !isIdle}>{t(language, "safe.backups.take")}</Button>
        <Button type="button" variant="outline" disabled={busy || !isIdle || !seen.snapshots.length} onClick={() => void act(vaultApi.checkBackups)}>{t(language, "safe.backups.check")}</Button>
      </form>
      <Outcome seen={seen} acting={acting} />
      {seen.snapshots.length ? (
        <>
          <ul className="flex flex-col gap-3">{seen.snapshots.map((backup) => <Backup key={backup.id} backup={backup} acting={acting} isIdle={isIdle} />)}</ul>
          <Quiet>{t(language, "safe.backups.stored", { bytes: formatBytesCompact(seen.stored_bytes) })}</Quiet>
        </>
      ) : <Quiet>{t(language, "safe.backups.none")}</Quiet>}
      <Folder key={seen.folder ?? ""} seen={seen} acting={acting} />
      <Elsewhere acting={acting} isIdle={isIdle} />
    </div>
  );
}
