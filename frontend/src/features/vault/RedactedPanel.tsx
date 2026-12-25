import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { redactedApi, type RedactedDocument, type RedactedVerdict, saveAsFile } from "@/api/redacted";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { hiddenRanges, placesOf } from "./hiding";
import { type Acting, Part, Problem, Quiet, useActing, when } from "./parts";

const PAGE = 600;
const LARGEST_FILE = 64 * 1024 * 1024;
const KINDS = ["secret", "rrn", "ssn", "card", "email", "phone", "home_path"];

type Hidden = ReadonlySet<number>;

function Pieces({ pieces, hidden, change }: { pieces: string[]; hidden: Hidden; change: (places: number[], hide: boolean) => void }) {
  const language = useAppStore((state) => state.language);
  const [page, setPage] = React.useState(0);
  const [last, setLast] = React.useState<number | null>(null);
  const pages = Math.max(1, Math.ceil(pieces.length / PAGE));
  const first = page * PAGE;
  const press = (event: React.MouseEvent, at: number) => {
    const from = event.shiftKey && last !== null ? Math.min(last, at) : at;
    const to = event.shiftKey && last !== null ? Math.max(last, at) : at;
    change(Array.from({ length: to - from + 1 }, (_, step) => from + step), !hidden.has(at));
    setLast(at);
  };
  return (
    <div className="flex flex-col gap-2">
      <div role="group" aria-label={t(language, "safe.redacted.text")} className="max-h-96 overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-border p-3 text-sm leading-7">
        {pieces.slice(first, first + PAGE).map((piece, step) => {
          const at = first + step;
          const isHidden = hidden.has(at);
          const look = isHidden ? "bg-foreground text-background" : "hover:bg-muted";
          if (!piece.trim()) return <span key={at} className={isHidden ? "bg-foreground" : undefined}>{piece}</span>;
          return <button key={at} type="button" aria-pressed={isHidden} className={`rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${look}`} onClick={(event) => press(event, at)}>{piece}</button>;
        })}
      </div>
      {pages > 1 ? (
        <div className="flex items-center gap-2 text-sm">
          <Button type="button" size="sm" variant="ghost" disabled={!page} onClick={() => setPage(page - 1)}>{t(language, "safe.redacted.previous")}</Button>
          <span className="tabular-nums">{page + 1} / {pages}</span>
          <Button type="button" size="sm" variant="ghost" disabled={page + 1 >= pages} onClick={() => setPage(page + 1)}>{t(language, "safe.redacted.next")}</Button>
        </div>
      ) : null}
    </div>
  );
}

function Hiding({ id, found, acting }: { id: string; found: RedactedDocument; acting: Acting }) {
  const { act, busy, language } = acting;
  const workspace = useAppStore((state) => state.workspaceId) || "personal";
  const field = React.useId();
  const [hidden, setHidden] = React.useState<Hidden>(new Set());
  const [words, setWords] = React.useState("");
  const [hideTitle, setHideTitle] = React.useState(false);
  const [showSource, setShowSource] = React.useState(false);
  const [saved, setSaved] = React.useState("");
  const change = (places: number[], hide: boolean) => {
    const next = new Set(hidden);
    for (const at of places) if (hide) next.add(at); else next.delete(at);
    setHidden(next);
    setSaved("");
  };
  const matches = React.useMemo(() => placesOf(found.pieces, words), [found.pieces, words]);
  const make = async () => {
    const share = await act(() => redactedApi.make({ document_id: id, workspace_id: workspace, root: found.root, hide: hiddenRanges(hidden), hide_title: hideTitle, show_source: showSource }));
    if (!share) return;
    saveAsFile("shared-document.redacted.json", share);
    setSaved(share.signer.fingerprint);
  };
  return (
    <div className="flex flex-col gap-3">
      <p className="font-medium">{found.title}</p>
      {found.suggested.length ? (
        <div className="flex flex-col gap-2">
          <Quiet>{t(language, "safe.redacted.suggested")}</Quiet>
          <ul className="flex flex-wrap gap-2">
            {found.suggested.map(({ from, to, kind }) => {
              const places = Array.from({ length: to - from }, (_, step) => from + step);
              const isHidden = places.every((at) => hidden.has(at));
              return <li key={`${from}-${to}-${kind}`}><Button type="button" size="sm" variant={isHidden ? "default" : "outline"} aria-pressed={isHidden} onClick={() => change(places, !isHidden)}>{t(language, `safe.redacted.kind.${KINDS.includes(kind) ? kind : "secret"}`)}: {found.pieces.slice(from, to).join("").slice(0, 40)}</Button></li>;
            })}
          </ul>
        </div>
      ) : null}
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); change(matches, true); setWords(""); }}>
        <div className="flex flex-col gap-1">
          <label htmlFor={field} className="text-sm">{t(language, "safe.redacted.words")}</label>
          <Input id={field} value={words} onChange={(event) => setWords(event.target.value)} />
        </div>
        <Button type="submit" variant="outline" disabled={!matches.length}>{t(language, "safe.redacted.hideAll")}</Button>
      </form>
      <Quiet>{t(language, "safe.redacted.press")}</Quiet>
      <Pieces pieces={found.pieces} hidden={hidden} change={change} />
      <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={hideTitle} onChange={() => setHideTitle(!hideTitle)} />{t(language, "safe.redacted.hideTitle")}</label>
      {found.source_sha256 ? <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={showSource} onChange={() => setShowSource(!showSource)} />{t(language, "safe.redacted.showSource")}</label> : null}
      <Quiet>{t(language, "safe.redacted.limits")}</Quiet>
      <Button type="button" className="self-start" disabled={busy || (!hidden.size && !hideTitle)} onClick={() => void make()}>{t(language, "safe.redacted.make")}</Button>
      {saved ? <p role="status" className="break-all text-sm">{t(language, "safe.redacted.made", { fingerprint: saved })}</p> : null}
    </div>
  );
}

function Verdict({ verdict }: { verdict: RedactedVerdict }) {
  const language = useAppStore((state) => state.language);
  if (verdict.problem || !verdict.checked) return <Problem text={t(language, `safe.check.${verdict.problem ?? "not_a_share"}`)} />;
  const { checked } = verdict;
  return (
    <div className="flex flex-col gap-2 text-sm">
      <p role="status" className="font-medium">{t(language, "safe.check.whole", { visible: checked.visible, hidden: checked.hidden })}</p>
      <p>{t(language, `safe.check.from.${checked.from}`)}</p>
      <p className="break-all text-muted-foreground">{t(language, "safe.check.fingerprint", { fingerprint: checked.fingerprint })} · {when(language, checked.made_at)}</p>
      <p className="font-medium">{checked.title ?? t(language, "safe.check.titleHidden")}</p>
      <div className="max-h-96 overflow-y-auto whitespace-pre-wrap break-words rounded-md border border-border p-3 leading-7">
        {checked.parts.map((part, at) => "text" in part
          ? <span key={at}>{part.text}</span>
          : <span key={at} className="mx-0.5 rounded-sm bg-foreground px-1 text-xs text-background">{t(language, "safe.check.hidden", { count: part.hidden })}</span>)}
      </div>
    </div>
  );
}

function Checking({ acting }: { acting: Acting }) {
  const { act, busy, language, setProblem } = acting;
  const id = React.useId();
  const [verdict, setVerdict] = React.useState<RedactedVerdict | null>(null);
  const check = async (file: File | undefined) => {
    setVerdict(null);
    if (!file) return;
    let share: unknown;
    try {
      if (file.size > LARGEST_FILE) throw new Error("too large");
      share = JSON.parse(await file.text());
    } catch {
      return setProblem(t(language, "safe.check.not_a_share"));
    }
    if (typeof share !== "object" || !share || Array.isArray(share)) return setProblem(t(language, "safe.check.not_a_share"));
    setVerdict(await act(() => redactedApi.check(share)));
  };
  return (
    <Part title={t(language, "safe.check")}>
      <label htmlFor={id} className="text-sm">{t(language, "safe.check.about")}</label>
      <input id={id} type="file" accept=".json,application/json" disabled={busy} className="text-sm" onChange={(event) => { void check(event.target.files?.[0]); event.target.value = ""; }} />
      {verdict ? <Verdict verdict={verdict} /> : null}
    </Part>
  );
}

export default function RedactedPanel() {
  const acting = useActing();
  const { act, busy, language, problem } = acting;
  const workspace = useAppStore((state) => state.workspaceId) || "personal";
  const id = React.useId();
  const [chosen, setChosen] = React.useState("");
  const [found, setFound] = React.useState<RedactedDocument | null>(null);
  const listed = useQuery({ queryKey: ["safe-documents", workspace], queryFn: redactedApi.documents });
  const documents = listed.data?.data.documents ?? [];
  const open = async (wanted: string) => {
    setChosen(wanted);
    setFound(null);
    if (wanted) setFound(await act(() => redactedApi.read(wanted, workspace)));
  };
  return (
    <div className="flex flex-col gap-4">
      <Problem text={problem} />
      <label htmlFor={id} className="text-sm">{t(language, "safe.redacted.which")}</label>
      <select id={id} className="h-10 rounded-md border border-border bg-card px-3 text-sm" value={chosen} disabled={busy} onChange={(event) => void open(event.target.value)}>
        <option value="">{t(language, documents.length ? "safe.choose" : "safe.redacted.none")}</option>
        {documents.map((document) => <option key={document.id} value={document.id}>{document.filename || document.title || document.id}</option>)}
      </select>
      {found ? <Hiding key={found.root} id={chosen} found={found} acting={acting} /> : null}
      <Checking acting={acting} />
    </div>
  );
}
