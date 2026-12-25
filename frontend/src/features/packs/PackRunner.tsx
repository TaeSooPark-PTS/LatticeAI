import * as React from "react";
import {
  answerPackQuestion, cancelPackRun, getPackRun, openPackFile, removeNearbyItem, savePackFile, startPack, takeNearbyItem,
  type InputSlot, type Pack, type PackAction, type PackError, type PackQuestion, type PackRun, type SentFile, type Text,
} from "@/api/packs";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import "@/i18n/packs";
import { useAppStore } from "@/store/appStore";
import { EarlierResults, useEarlierResults, type Picked } from "./EarlierResults";
import { LOOK_MS, sendTo } from "./files";
import { nearbyLink, OpenNearby, ReceivedItems, type NearbyItem } from "./Nearby";
import { initial, labelOf } from "./schema";
import { SchemaForm } from "./SchemaForm";

const MOST_SHOWN = 8;
const known = new Set(["converter", "denied", "invalid_input", "not_found", "timed_out", "limit_exceeded", "cancelled", "unavailable", "unsupported", "conflict", "internal"]);

function Failure({ code, message }: { code?: string; message?: string }) {
  const language = useAppStore((state) => state.language);
  return (
    <div role="alert" className="rounded-md border border-destructive/40 bg-destructive/10 p-3 text-sm">
      <p>{t(language, code && known.has(code) ? `packs.error.${code}` : "packs.failed")}</p>
      {message ? <p className="mt-1 break-words text-xs text-muted-foreground">{message}</p> : null}
    </div>
  );
}

export function Question({ question, onAnswer }: { question: PackQuestion; onAnswer: (approve: boolean) => void }) {
  const language = useAppStore((state) => state.language);
  return (
    <div role="alertdialog" aria-label={t(language, "packs.question")} className="flex flex-col gap-2 rounded-md border border-warning/50 bg-warning/10 p-3 text-sm">
      <p className="font-medium">{t(language, "packs.question")}</p>
      <p className="break-words">{question.summary}</p>
      <pre className="max-h-40 overflow-auto rounded bg-muted/60 p-2 text-xs">{JSON.stringify(question.payload, null, 2)}</pre>
      <div className="flex gap-2">
        <Button type="button" size="sm" onClick={() => onAnswer(true)}>{t(language, "packs.approve")}</Button>
        <Button type="button" size="sm" variant="outline" onClick={() => onAnswer(false)}>{t(language, "packs.refuse")}</Button>
      </div>
    </div>
  );
}

function Rows({ rows }: { rows: Array<Record<string, unknown>> }) {
  const columns = [...new Set(rows.flatMap((row) => Object.keys(row)))];
  return (
    <div className="max-h-96 overflow-auto rounded-md border border-border">
      <table className="w-full text-left text-sm">
        <thead className="sticky top-0 bg-muted"><tr>{columns.map((column) => <th key={column} scope="col" className="px-2 py-1.5 font-medium">{labelOf(column)}</th>)}</tr></thead>
        <tbody>
          {rows.map((row, index) => (
            <tr key={index} className="border-t border-border">
              {columns.map((column) => <td key={column} className="px-2 py-1.5 align-top"><Output value={row[column]} /></td>)}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

const isRecord = (value: unknown): value is Record<string, unknown> => Boolean(value) && typeof value === "object" && !Array.isArray(value);

function Output({ value }: { value: unknown }) {
  if (value === null || value === undefined) return <span className="text-muted-foreground">—</span>;
  if (typeof value !== "object") return <span className="whitespace-pre-wrap break-words">{String(value)}</span>;
  if (Array.isArray(value)) {
    if (value.length && value.every(isRecord)) return <Rows rows={value} />;
    return <pre className="max-h-64 overflow-auto whitespace-pre-wrap text-xs">{JSON.stringify(value)}</pre>;
  }
  return (
    <dl className="grid gap-x-4 gap-y-2 sm:grid-cols-[auto_1fr]">
      {Object.entries(value).map(([key, entry]) => (
        <React.Fragment key={key}>
          <dt className="text-sm text-muted-foreground">{labelOf(key)}</dt>
          <dd className="min-w-0 text-sm"><Output value={entry} /></dd>
        </React.Fragment>
      ))}
    </dl>
  );
}

function Picture({ run, index, name }: { run: string; index: number; name: string }) {
  const [url, setUrl] = React.useState("");
  React.useEffect(() => {
    let made = "";
    let gone = false;
    void openPackFile(run, index).then((file) => {
      if (!("url" in file)) return;
      made = file.url;
      if (gone) URL.revokeObjectURL(made);
      else setUrl(made);
    });
    return () => {
      gone = true;
      if (made) URL.revokeObjectURL(made);
    };
  }, [run, index]);
  return url ? <img src={url} alt={name} className="max-h-96 max-w-full rounded-md border border-border bg-white object-contain" /> : null;
}

const pictures = new Set(["image/avif", "image/gif", "image/jpeg", "image/png", "image/svg+xml", "image/webp"]);

function Done({ run }: { run: PackRun }) {
  const language = useAppStore((state) => state.language);
  const [error, setError] = React.useState("");
  const result = run.result;
  if (!result) return null;
  const waiting = result.proposals.length + result.effects.length;
  const link = nearbyLink(run.id, result.output);
  return (
    <section aria-label={t(language, "packs.result")} className="flex flex-col gap-3 rounded-md border border-border p-3">
      <p className="text-sm font-medium" role="status">{t(language, "packs.done")}</p>
      {waiting ? <p className="text-sm">{t(language, "packs.proposed", { count: String(waiting) })}</p> : null}
      {result.files.length ? (
        <div className="flex flex-wrap gap-2">
          {result.files.map((file, index) => (
            <Button key={file.name} type="button" size="sm" variant="outline" onClick={async () => setError((await savePackFile(run.id, index, file.name)).error ?? "")}>
              {t(language, "packs.download", { name: file.name })}
            </Button>
          ))}
        </div>
      ) : null}
      {error ? <Failure message={error} /> : null}
      {result.files.map((file, index) => ({ file, index })).filter(({ file }) => pictures.has(file.media_type)).slice(0, MOST_SHOWN)
        .map(({ file, index }) => <Picture key={file.name} run={run.id} index={index} name={file.name} />)}
      {link ? <OpenNearby link={link} /> : <Output value={result.output} />}
    </section>
  );
}

function usePackRun() {
  const [id, setId] = React.useState("");
  const [run, setRun] = React.useState<PackRun | null>(null);
  const [questions, setQuestions] = React.useState<PackQuestion[]>([]);
  React.useEffect(() => {
    if (!id) return undefined;
    let timer = 0;
    let gone = false;
    const look = async () => {
      const seen = await getPackRun(id);
      if (gone) return;
      if (seen.ok) {
        setRun(seen.data.run);
        setQuestions(seen.data.questions);
        if (seen.data.run.status !== "running") return;
      } else if (seen.status === 404) {
        setRun({ id, pack: "", action: "", permille: 0, message: "", status: "failed", error: { code: "not_found", message: "" } });
        return;
      }
      timer = window.setTimeout(look, LOOK_MS);
    };
    void look();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [id]);
  const follow = (next: string) => {
    setRun(null);
    setQuestions([]);
    setId(next);
  };
  return { run, questions, follow, answered: (gone: string) => setQuestions((all) => all.filter((one) => one.id !== gone)) };
}

function ActionForm({ pack, action }: { pack: Pack; action: PackAction }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const [input, setInput] = React.useState<unknown>(() => initial(action.input));
  const [files, setFiles] = React.useState<Record<string, File[]>>({});
  const [sending, setSending] = React.useState(false);
  const [picked, setPicked] = React.useState<Record<string, Picked[]>>({});
  const [received, setReceived] = React.useState<NearbyItem[]>([]);
  const read = React.useRef<NearbyItem[]>([]);
  const [error, setError] = React.useState<Partial<PackError> | null>(null);
  const { run, questions, follow, answered } = usePackRun();
  const busy = sending || run?.status === "running";
  const results = useEarlierResults(run?.status);
  const nearbySlot = pack.manifest.capabilities.nearby ? action.inputs?.find((slot) => slot.many)?.slot : undefined;
  const missing = (action.inputs ?? []).some((slot) => slot.required && !files[slot.slot]?.length && !picked[slot.slot]?.length
    && !(slot.slot === nearbySlot && received.length));
  const status = run?.status;
  React.useEffect(() => {
    if (status !== "done" || !read.current.length) return;
    for (const { box, item } of read.current) void removeNearbyItem(box, item);
    read.current = [];
    setReceived([]);
  }, [status]);

  const start = async () => {
    setSending(true);
    setError(null);
    follow("");
    try {
      const about = { locale: language, utc_offset_minutes: -new Date().getTimezoneOffset() };
      const sent: SentFile[] = [];
      for (const slot of action.inputs ?? []) {
        const chosen = picked[slot.slot] ?? [];
        for (const file of slot.many || !chosen.length ? files[slot.slot] ?? [] : []) {
          const one = await sendTo(slot, file, about);
          if ("error" in one) return setError(one.error);
          sent.push(one.file);
        }
        for (const result of chosen) sent.push({ slot: slot.slot, ...result });
        for (const { box, item } of slot.slot === nearbySlot ? received : []) {
          const taken = await takeNearbyItem(box, item);
          if (!taken.ok) return setError({ message: taken.error });
          sent.push({ slot: slot.slot, file: taken.data.file });
        }
      }
      read.current = received;
      const order = { action: action.name, input, files: sent, ...about };
      const started = await startPack(pack.manifest.id, order);
      if (!started.ok) return setError({ message: started.error });
      follow(started.data.run);
    } finally {
      setSending(false);
    }
  };

  const slotField = (slot: InputSlot) => (
    <div key={slot.slot} className="flex flex-col gap-1.5">
      <label htmlFor={`${id}-file-${slot.slot}`} className="text-sm font-medium">
        {t(language, "packs.file", { slot: labelOf(slot.slot) })} {slot.required ? null : <span className="font-normal text-muted-foreground">{t(language, "packs.optional")}</span>}
      </label>
      <input id={`${id}-file-${slot.slot}`} type="file" multiple={slot.many} className="text-sm"
        onChange={(event) => setFiles({ ...files, [slot.slot]: [...(event.target.files ?? [])] })} />
      {slot.slot === nearbySlot ? <ReceivedItems pack={pack.manifest.id} picked={received} onPick={setReceived} /> : null}
      <EarlierResults slot={slot} results={results} picked={picked[slot.slot] ?? []} onPick={(next) => setPicked({ ...picked, [slot.slot]: next })} />
    </div>
  );

  return (
    <form className="flex flex-col gap-4" onSubmit={(event) => { event.preventDefault(); void start(); }}>
      <p className="text-sm text-muted-foreground">{action.description[language as keyof Text]}</p>
      {(action.inputs ?? []).map(slotField)}
      <SchemaForm id={`${id}-input`} schema={action.input} value={input} onChange={setInput} />
      <div className="flex gap-2">
        <Button type="submit" disabled={busy || missing}>{t(language, "packs.run")}</Button>
        {run?.status === "running" ? (
          <Button type="button" variant="outline" onClick={() => void cancelPackRun(run.id)}>{t(language, "packs.stop")}</Button>
        ) : null}
      </div>
      {busy ? (
        <div className="flex flex-col gap-1.5" role="status">
          <p className="text-sm">{t(language, "packs.running", { message: run?.message ?? "" })}</p>
          <progress className="w-full" max={1000} value={run?.permille || undefined} />
        </div>
      ) : null}
      {questions.map((question) => (
        <Question key={question.id} question={question} onAnswer={(approve) => {
          answered(question.id);
          void answerPackQuestion(question.id, approve);
        }} />
      ))}
      {error === null ? null : <Failure code={error.code} message={error.message} />}
      {run?.status === "failed" ? <Failure code={run.error?.code} message={run.error?.message} /> : null}
      {run?.status === "done" ? <Done run={run} /> : null}
    </form>
  );
}

export function PackRunner({ pack }: { pack: Pack }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const { actions } = pack.manifest;
  const [name, setName] = React.useState(actions[0]?.name ?? "");
  const action = actions.find((one) => one.name === name) ?? actions[0];
  if (!action) return null;
  return (
    <div className="flex flex-col gap-4 border-t border-border pt-4">
      {actions.length > 1 ? (
        <div className="flex flex-col gap-1.5">
          <label htmlFor={id} className="text-sm font-medium">{t(language, "packs.action")}</label>
          <select id={id} value={action.name} className="h-10 rounded-md border border-input bg-background px-3 text-sm" onChange={(event) => setName(event.target.value)}>
            {actions.map((one) => <option key={one.name} value={one.name}>{one.title[language as keyof Text]}</option>)}
          </select>
        </div>
      ) : null}
      <ActionForm key={action.name} pack={pack} action={action} />
    </div>
  );
}
