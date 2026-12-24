import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { keepMeeting, listMeetings, readMeeting, removeMeeting, type Meeting, type MeetingAction, type Segment } from "@/api/speech";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";
import "@/i18n/voice";
import { useAppStore } from "@/store/appStore";
import { startMeeting, type MeetingOrder, type MeetingRun } from "./meetingRun";

const SpeechModels = React.lazy(() => import("./SpeechModels"));
const meetingsKey = ["meetings"];

const clock = (ms: number) => `${Math.floor(ms / 60_000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, "0")}`;

export function ownerName(action: MeetingAction, language: Language): string {
  if (!action.owner) return t(language, "voice.owner.unknown");
  return action.owner.kind === "person" ? action.owner.name : t(language, `voice.owner.${action.owner.kind}`);
}

function Transcript({ segments, marked }: { segments: Segment[]; marked?: string | null }) {
  const language = useAppStore((state) => state.language);
  const active = React.useRef<HTMLLIElement>(null);
  React.useEffect(() => active.current?.scrollIntoView?.({ block: "nearest" }), [marked]);
  return (
    <ol className="flex max-h-72 flex-col gap-1 overflow-auto text-sm" aria-label={t(language, "voice.transcript")}>
      {segments.map((segment) => (
        <li key={`${segment.source}-${segment.key}`} ref={segment.key === marked ? active : undefined} aria-current={segment.key === marked || undefined} className={segment.key === marked ? "rounded bg-accent px-1" : "px-1"}>
          <time className="mr-2 text-xs text-muted-foreground">{clock(segment.start_ms)}</time>
          {segment.source === "system" ? <Badge variant="muted">{t(language, "voice.source.system")}</Badge> : null} {segment.text}
        </li>
      ))}
    </ol>
  );
}

function Notes({ meeting, onClose }: { meeting: Meeting; onClose: () => void }) {
  const language = useAppStore((state) => state.language);
  const queries = useQueryClient();
  const query = useQuery({ queryKey: [...meetingsKey, meeting.id], queryFn: () => readMeeting(meeting.id) });
  const [left, setLeft] = React.useState<string[]>([]);
  const [marked, setMarked] = React.useState<string | null>(null);
  const [message, setMessage] = React.useState<string | null>(null);
  const notes = query.data?.data;
  if (!notes) return <p role="status">{query.data?.error ?? t(language, "voice.loading")}</p>;
  const chosen = notes.actions.filter((action) => !left.includes(action.id));
  const keep = async () => {
    const result = await keepMeeting(meeting.id, chosen.map((action) => action.id));
    setMessage(result.ok ? t(language, "voice.kept") : result.error || t(language, "voice.trouble.keep"));
    await queries.invalidateQueries({ queryKey: meetingsKey });
  };
  return (
    <section className="flex flex-col gap-3 rounded-md border border-border p-3" aria-label={meeting.title}>
      <div className="flex items-center justify-between gap-2">
        <strong>{meeting.title}</strong>
        <Button size="sm" variant="outline" onClick={onClose}>{t(language, "voice.close")}</Button>
      </div>
      <h4 className="text-sm font-medium">{t(language, "voice.actions")}</h4>
      {notes.actions.length ? (
        <ul className="flex flex-col gap-1 text-sm">
          {notes.actions.map((action) => (
            <li key={action.id} className="flex flex-wrap items-center gap-2">
              <label className="flex items-center gap-2">
                <input type="checkbox" checked={!left.includes(action.id)} onChange={() => setLeft((now) => (now.includes(action.id) ? now.filter((id) => id !== action.id) : [...now, action.id]))} />
                {action.text}
              </label>
              <Badge variant="muted">{ownerName(action, language)}</Badge>
              {action.due ? <Badge variant="muted">{action.due.on ?? action.due.said}</Badge> : null}
              {action.evidence.map((proof) => (
                <button key={proof.segment} type="button" className="text-xs underline" aria-label={t(language, "voice.evidence", { time: clock(proof.start_ms) })} onClick={() => setMarked(proof.segment)}>{clock(proof.start_ms)}</button>
              ))}
            </li>
          ))}
        </ul>
      ) : <p className="text-sm text-muted-foreground">{t(language, "voice.noActions")}</p>}
      <Transcript segments={notes.segments} marked={marked} />
      <p className="text-xs text-muted-foreground">{t(language, "voice.keepHint")}</p>
      <div className="flex items-center gap-2">
        <Button size="sm" disabled={!notes.segments.length} onClick={() => void keep()}>{t(language, meeting.in_graph ? "voice.keepAgain" : "voice.keep")}</Button>
        {message ? <span role="status" className="text-sm">{message}</span> : null}
      </div>
    </section>
  );
}

export default function MeetingsPanel() {
  const language = useAppStore((state) => state.language);
  const queries = useQueryClient();
  const query = useQuery({ queryKey: meetingsKey, queryFn: listMeetings });
  const [title, setTitle] = React.useState("");
  const [system, setSystem] = React.useState(false);
  const [phase, setPhase] = React.useState<"idle" | "running" | "ending">("idle");
  const [progress, setProgress] = React.useState<number | null>(null);
  const [segments, setSegments] = React.useState<Segment[]>([]);
  const [trouble, setTrouble] = React.useState<string | null>(null);
  const [opened, setOpened] = React.useState<string | null>(null);
  const run = React.useRef<MeetingRun | null>(null);
  React.useEffect(() => () => run.current?.end(), []);
  const refresh = () => queries.invalidateQueries({ queryKey: meetingsKey });
  const start = async (order: Partial<MeetingOrder>) => {
    setPhase("running");
    setTrouble(null);
    setSegments([]);
    setProgress(order.file ? 0 : null);
    run.current = await startMeeting(
      { title: title.trim() || order.file?.name || t(language, "voice.untitled"), language, ...order },
      {
        onSegment: (segment) => setSegments((now) => [...now.filter((item) => item.key !== segment.key || item.source !== segment.source), segment].sort((a, b) => a.start_ms - b.start_ms)),
        onProgress: setProgress,
        onEnd(problem) {
          setPhase("idle");
          setTrouble(problem);
          void refresh();
        },
      },
    );
  };
  const end = () => {
    setPhase("ending");
    run.current?.end();
  };
  const meetings = query.data?.data.meetings ?? [];
  const shown = meetings.find((meeting) => meeting.id === opened);
  return (
    <section className="flex flex-col gap-4" aria-label={t(language, "voice.meetings")}>
      <p className="text-sm text-muted-foreground">{t(language, "voice.meetings.hint")}</p>
      <Input aria-label={t(language, "voice.meeting.title")} placeholder={t(language, "voice.meeting.title")} value={title} disabled={phase !== "idle"} onChange={(event) => setTitle(event.target.value)} />
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={system} disabled={phase !== "idle"} onChange={(event) => setSystem(event.target.checked)} />
        {t(language, "voice.meeting.system")}
      </label>
      <div className="flex flex-wrap items-center gap-2">
        {phase === "idle" ? (
          <>
            <Button size="sm" onClick={() => void start({ system })}>{t(language, "voice.meeting.start")}</Button>
            <label className="cursor-pointer text-sm underline">
              {t(language, "voice.meeting.file")}
              <input
                type="file"
                accept="audio/*"
                className="sr-only"
                onChange={(event) => {
                  const file = event.target.files?.[0];
                  event.currentTarget.value = "";
                  if (file) void start({ file });
                }}
              />
            </label>
          </>
        ) : (
          <Button size="sm" disabled={phase === "ending"} onClick={end}>{t(language, phase === "ending" ? "voice.meeting.ending" : "voice.meeting.end")}</Button>
        )}
        {progress !== null && phase !== "idle" ? <progress value={progress} aria-label={t(language, "voice.meeting.progress")} /> : null}
      </div>
      {trouble ? <p role="alert" className="text-sm text-destructive">{t(language, trouble)}</p> : null}
      {trouble === "voice.trouble.models" ? <React.Suspense fallback={null}><SpeechModels /></React.Suspense> : null}
      {phase !== "idle" ? <Transcript segments={segments} /> : null}
      <ul className="flex flex-col gap-2">
        {meetings.map((meeting) => (
          <li key={meeting.id} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border p-2 text-sm">
            <button type="button" className="text-left" onClick={() => setOpened(meeting.id)}>
              <strong>{meeting.title}</strong> <span className="text-xs text-muted-foreground">{new Date(meeting.started_at).toLocaleString(language)}</span>
            </button>
            <span className="flex items-center gap-2">
              {meeting.in_graph ? <Badge variant="success">{t(language, "voice.inGraph")}</Badge> : null}
              <Button size="sm" variant="outline" aria-label={t(language, "voice.removeNamed", { name: meeting.title })} onClick={async () => { await removeMeeting(meeting.id); await refresh(); }}>{t(language, "voice.remove")}</Button>
            </span>
          </li>
        ))}
      </ul>
      {meetings.length ? null : <p className="text-sm text-muted-foreground">{t(language, "voice.noMeetings")}</p>}
      {shown ? <Notes key={shown.id} meeting={shown} onClose={() => setOpened(null)} /> : null}
    </section>
  );
}
