import { hold } from "@/lib/held";
import { listSpeechModels, type Segment } from "@/api/speech";
import { openMicrophone, RATE, readSound, shareSystemSound } from "./audio";
import { choose, localTime, troubleKey } from "./choose";
import { MEETING, openLink, SYSTEM, type Link, type VoiceEvent } from "./link";

const PIECE = RATE / 10;
const MOST_WAITING = 256 * 1024;

export type MeetingRun = { id: string; end: () => void };
export type MeetingHandlers = {
  onSegment: (segment: Segment) => void;
  onProgress: (part: number) => void;
  onEnd: (trouble: string | null) => void;
};
export type MeetingOrder = { title: string; language: string; system?: boolean; file?: File };

const pause = () => new Promise((resolve) => window.setTimeout(resolve, 20));

export async function startMeeting(order: MeetingOrder, handlers: MeetingHandlers): Promise<MeetingRun | null> {
  const parts: Array<{ close: () => void }> = [{ close: hold() }];
  let over = false;
  const finish = (trouble: string | null) => {
    if (over) return;
    over = true;
    parts.forEach((part) => part.close());
    handlers.onEnd(trouble);
  };
  const keep = (part: { close: () => void }) => {
    if (over) part.close();
    else parts.push(part);
  };
  const hear = (event: VoiceEvent) => {
    if (event.event === "meeting_segment") handlers.onSegment(event.segment);
    else if (event.event === "meeting_ended") finish(event.written.failed ? "voice.trouble.partly" : null);
    else if (event.event === "failed") finish("voice.trouble.meeting");
    else if (event.event === "ended") finish("voice.trouble.ended");
  };
  const stream = async (link: Link, samples: Int16Array) => {
    for (let start = 0; start < samples.length && !over; start += PIECE) {
      while (link.waiting() > MOST_WAITING && !over) await pause();
      link.sound(MEETING, samples.subarray(start, start + PIECE));
      handlers.onProgress(Math.min(1, (start + PIECE) / samples.length));
    }
    link.ask({ type: "meeting_end" });
  };
  try {
    const models = (await listSpeechModels()).data;
    const choice = models.available ? choose(models.models, order.language) : null;
    if (!choice) {
      finish("voice.trouble.models");
      return null;
    }
    const recorded = order.file ? await readSound(order.file) : null;
    const system = order.system ? await shareSystemSound() : null;
    if (system) keep({ close: () => system.getTracks().forEach((track) => track.stop()) });
    const id = recorded ? `file-${recorded.digest.slice(0, 40)}` : crypto.randomUUID();
    const link = await openLink({ onEvent: hear, onClose: () => finish("voice.trouble.ended") });
    keep(link);
    const began = order.file ? new Date(order.file.lastModified) : new Date();
    link.ask({
      type: "meeting_start", id, title: order.title, started_at: localTime(began),
      activity: choice.activity, recognizer: choice.recognizer, language: order.language,
    });
    if (recorded) {
      void stream(link, recorded.samples);
    } else {
      keep(await openMicrophone((samples) => link.sound(MEETING, samples)));
      if (system) keep(await openMicrophone((samples) => link.sound(SYSTEM, samples), system));
    }
    return {
      id,
      end: () => link.ask({ type: "meeting_end" }),
    };
  } catch (error) {
    finish(troubleKey(error));
    return null;
  }
}
