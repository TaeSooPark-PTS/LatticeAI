import { vi } from "vitest";
import type { SpeechModel } from "@/api/speech";

export class FakeSocket {
  static readonly OPEN = 1;
  static all: FakeSocket[] = [];
  static refuse = false;
  static waiting = 0;
  readyState = 1;
  bufferedAmount = FakeSocket.waiting;
  binaryType = "";
  sent: Array<string | Uint8Array> = [];
  closed = false;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;

  constructor(readonly url: string) {
    FakeSocket.all.push(this);
    queueMicrotask(() => (FakeSocket.refuse ? this.onclose?.() : this.onopen?.()));
  }

  send(data: string | Uint8Array) {
    this.sent.push(data);
  }

  close() {
    this.closed = true;
  }

  tell(event: object) {
    this.onmessage?.({ data: JSON.stringify(event) });
  }

  asked(): Array<Record<string, unknown>> {
    return this.sent.filter((item): item is string => typeof item === "string").map((item) => JSON.parse(item));
  }

  static last(): FakeSocket {
    return FakeSocket.all[FakeSocket.all.length - 1]!;
  }
}

export class FakeNode {
  static all: FakeNode[] = [];
  port = { onmessage: null as null | ((event: { data: unknown }) => void), postMessage: vi.fn() };
  constructor(_: unknown, readonly name: string) {
    FakeNode.all.push(this);
  }
  connect(next: unknown) {
    return next;
  }
  static last(name: string): FakeNode {
    return FakeNode.all.filter((node) => node.name === name).pop()!;
  }
}

export const track = () => ({ stop: vi.fn() });
export const stream = (sound = [track()], video = [track()]) => ({ getTracks: () => [...sound, ...video], getAudioTracks: () => sound, getVideoTracks: () => video });

export function installFakeSound() {
  FakeSocket.all = [];
  FakeSocket.refuse = false;
  FakeSocket.waiting = 0;
  FakeNode.all = [];
  const context = { closed: 0, broken: false };
  class FakeContext {
    sampleRate: number;
    destination = {};
    audioWorklet = { addModule: () => (context.broken ? Promise.reject(new Error("worklet")) : Promise.resolve()) };
    constructor(options?: { sampleRate?: number }) {
      this.sampleRate = options?.sampleRate ?? 48_000;
    }
    createMediaStreamSource() {
      return { connect: (node: unknown) => node };
    }
    resume() {
      return Promise.resolve();
    }
    close() {
      context.closed += 1;
      return Promise.resolve();
    }
  }
  const media = { getUserMedia: vi.fn(async () => stream()), getDisplayMedia: vi.fn(async () => stream()) };
  vi.stubGlobal("WebSocket", FakeSocket);
  vi.stubGlobal("AudioWorkletNode", FakeNode);
  vi.stubGlobal("AudioContext", FakeContext);
  vi.stubGlobal("MediaStream", class { constructor(readonly tracks: Array<{ stop: () => void }>) {} getTracks() { return this.tracks; } });
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: media });
  return { context, media };
}

export const speechModel = (change: Partial<SpeechModel>): SpeechModel => ({
  name: "whisper-base", title: "Whisper Base", kind: "recognition", license: "MIT", source: "https://models.test", languages: ["ko", "en"],
  installed: true, bytes: 148_000_000, installing: null, error: null, ...change,
});
export const allModels = [
  speechModel({}),
  speechModel({ name: "vad", title: "VAD", kind: "voice_activity", languages: [], bytes: 1_000 }),
  speechModel({ name: "tone", title: "Tone", kind: "synthesis", notice: "Synthetic voice terms." }),
];
