import { toFloat, toInteger } from "./pcm";
import worklet from "./sound.worklet.ts?worker&url";

export const RATE = 16_000;
const MOST_FILE_SECONDS = 3 * 60 * 60;

export type Microphone = { close: () => void };
export type Speaker = {
  rate: number;
  play: (epoch: number, samples: Int16Array) => void;
  cut: (epoch?: number) => void;
  hold: (held: boolean) => void;
  close: () => void;
};

const wanted: MediaTrackConstraints = { echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1 };

export async function openMicrophone(onSound: (samples: Int16Array) => void, given?: MediaStream): Promise<Microphone> {
  const stream = given ?? (await navigator.mediaDevices.getUserMedia({ audio: wanted }));
  const context = new AudioContext({ sampleRate: RATE });
  const close = () => {
    stream.getTracks().forEach((track) => track.stop());
    void context.close();
  };
  try {
    await context.audioWorklet.addModule(worklet);
    const node = new AudioWorkletNode(context, "lattice-microphone", { outputChannelCount: [1] });
    node.port.onmessage = ({ data }: MessageEvent<Int16Array>) => onSound(data);
    context.createMediaStreamSource(stream).connect(node).connect(context.destination);
    await context.resume();
  } catch (error) {
    close();
    throw error;
  }
  return { close };
}

export async function shareSystemSound(): Promise<MediaStream> {
  const stream = await navigator.mediaDevices.getDisplayMedia({ audio: true, video: true });
  stream.getVideoTracks().forEach((track) => track.stop());
  const sound = stream.getAudioTracks();
  if (!sound.length) throw new Error("no-system-sound");
  return new MediaStream(sound);
}

export async function openSpeaker(onPlaying: (playing: boolean) => void): Promise<Speaker> {
  const context = new AudioContext();
  await context.audioWorklet.addModule(worklet);
  const node = new AudioWorkletNode(context, "lattice-speaker", { numberOfInputs: 0, outputChannelCount: [1] });
  node.port.onmessage = ({ data }: MessageEvent<boolean>) => onPlaying(data);
  node.connect(context.destination);
  await context.resume();
  let current = 0;
  return {
    rate: context.sampleRate,
    play(epoch, samples) {
      if (epoch < current) return;
      const sound = toFloat(samples);
      node.port.postMessage(sound, [sound.buffer]);
    },
    cut(epoch = current) {
      current = epoch;
      node.port.postMessage(null);
    },
    hold: (held) => node.port.postMessage(held),
    close: () => void context.close(),
  };
}

export async function readSound(file: File): Promise<{ digest: string; samples: Int16Array }> {
  const bytes = await file.arrayBuffer();
  const digest = [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  const sound = await new OfflineAudioContext(1, 1, RATE).decodeAudioData(bytes);
  if (sound.duration > MOST_FILE_SECONDS) throw new Error("too-long");
  const mixed = new Float32Array(sound.length);
  for (let channel = 0; channel < sound.numberOfChannels; channel += 1) {
    sound.getChannelData(channel).forEach((sample, index) => {
      mixed[index]! += sample / sound.numberOfChannels;
    });
  }
  return { digest, samples: toInteger(mixed) };
}
