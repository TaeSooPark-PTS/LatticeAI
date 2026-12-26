import { apiBase, del, get, post } from "./base";
import { useAppStore } from "@/store/appStore";

const root = "/api/speech";
const meetingPath = (id: string, what = "") => `${root}/meetings/${encodeURIComponent(id)}${what}`;
const modelPath = (name: string) => `${root}/models/${encodeURIComponent(name)}`;

export type SpeechModel = {
  name: string;
  title: string;
  kind: "voice_activity" | "recognition" | "synthesis" | "pack";
  license: string;
  source: string;
  languages: string[];
  notice?: string;
  installed: boolean;
  bytes: number;
  installing: number | null;
  error: string | null;
  tasks?: string[];
};
export type SpeechModels = { available: boolean; reason: string | null; models: SpeechModel[] };
export type Meeting = { id: string; title: string; started_at: string; ended: boolean; in_graph: boolean; segments: number; updated_at: string };
export type Segment = { key: string; source: "microphone" | "system"; start_ms: number; end_ms: number; text: string };
export type Owner = { kind: "speaker" | "group" | "listener" } | { kind: "person"; name: string };
export type MeetingAction = {
  id: string;
  text: string;
  owner: Owner | null;
  due: { said: string; on: string | null } | null;
  evidence: Array<{ segment: string; source: string; start_ms: number; end_ms: number }>;
};
export type MeetingNotes = { meeting: Meeting; segments: Segment[]; actions: MeetingAction[] };

const noModels: SpeechModels = { available: false, reason: null, models: [] };

export const listSpeechModels = () => get(`${root}/models`, noModels);
export const installSpeechModel = (name: string, noticeSeen: boolean) => post(modelPath(name), { notice_seen: noticeSeen }, {});
export const removeSpeechModel = (name: string) => del(modelPath(name), {});
export const listMeetings = () => get(`${root}/meetings`, { meetings: [] as Meeting[] });
export const readMeeting = (id: string) => get(meetingPath(id), null as MeetingNotes | null);
export const removeMeeting = (id: string) => del(meetingPath(id), {});
export const keepMeeting = (id: string, actions: string[]) => post(meetingPath(id, "/graph"), { actions }, {});

export async function speechAddress(): Promise<string> {
  const base = (await apiBase()) || window.location.origin;
  const url = new URL(`${root}/live`, base);
  url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
  const workspace = useAppStore.getState().workspaceId;
  if (workspace) url.searchParams.set("workspace_id", workspace);
  return url.toString();
}
