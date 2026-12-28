import { hold } from "@/lib/held";
import { speechAddress, type Segment } from "@/api/speech";

export type VoiceEvent =
  | { event: "speech_started"; audio_epoch: number }
  | { event: "speech_suspected" | "speech_dismissed" | "speech_ended" | "released" | "stopped" | "hush" }
  | { event: "partial"; stable: string; tentative: string }
  | { event: "segment"; text: string; command: { command: "stop" | "retarget" | "say" } }
  | { event: "revoke"; reason: string; audio_epoch: number; receipts: unknown[] }
  | { event: "meeting_segment"; meeting: string; segment: Segment }
  | { event: "meeting_ended"; written: { failed: number } }
  | { event: "done"; what: string }
  | { event: "deafened"; reason: string }
  | { event: "failed"; what: string; reason: string }
  | { event: "ended"; unexpected: boolean }
  | { event: "spoken" };

export type Source = 0 | 1 | 2;
export const TALK: Source = 0;
export const MEETING: Source = 1;
export const SYSTEM: Source = 2;

export type Handlers = {
  onEvent: (event: VoiceEvent) => void;
  onSound?: (epoch: number, samples: Int16Array) => void;
  onClose: () => void;
};
export type Link = {
  ask: (message: { type: string; [key: string]: unknown }) => void;
  sound: (source: Source, samples: Int16Array) => void;
  waiting: () => number;
  close: () => void;
};

export async function openLink({ onEvent, onSound, onClose }: Handlers): Promise<Link> {
  const socket = new WebSocket(await speechAddress());
  socket.binaryType = "arraybuffer";
  const send = (data: string | Uint8Array<ArrayBuffer>) => {
    if (socket.readyState === WebSocket.OPEN) socket.send(data);
  };
  await new Promise<void>((resolve, reject) => {
    socket.onopen = () => resolve();
    socket.onclose = () => reject(new Error("closed"));
  });
  const letGo = hold();
  socket.onclose = () => {
    letGo();
    onClose();
  };
  socket.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
    if (typeof data === "string") onEvent(JSON.parse(data) as VoiceEvent);
    else onSound?.(Number(new DataView(data).getBigUint64(0, true)), new Int16Array(data, 8));
  };
  return {
    ask: (message) => send(JSON.stringify(message)),
    sound(source, samples) {
      const message = new Uint8Array(1 + samples.byteLength);
      message[0] = source;
      message.set(new Uint8Array(samples.buffer, samples.byteOffset, samples.byteLength), 1);
      send(message);
    },
    waiting: () => socket.bufferedAmount,
    close() {
      letGo();
      socket.onclose = null;
      socket.close();
    },
  };
}
