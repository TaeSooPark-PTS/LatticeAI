import { Framer, PlayQueue } from "./pcm";

type Processor = { readonly port: MessagePort };
type Scope = {
  AudioWorkletProcessor: new () => Processor;
  registerProcessor: (name: string, processor: new () => Processor) => void;
};

const scope = globalThis as unknown as Scope;
const FRAME = 160;

class Microphone extends scope.AudioWorkletProcessor {
  private framer = new Framer(FRAME, (frame) => this.port.postMessage(frame, [frame.buffer]));

  process(inputs: Float32Array[][]): boolean {
    const heard = inputs[0]?.[0];
    if (heard) this.framer.push(heard);
    return true;
  }
}

class Speaker extends scope.AudioWorkletProcessor {
  private queue = new PlayQueue();
  private playing = false;
  private held = false;

  constructor() {
    super();
    this.port.onmessage = ({ data }: MessageEvent<Float32Array | boolean | null>) => {
      if (typeof data === "boolean") this.held = data;
      else if (data) this.queue.push(data);
      else {
        this.queue.clear();
        this.held = false;
      }
    };
  }

  process(_: Float32Array[][], outputs: Float32Array[][]): boolean {
    if (this.held) return true;
    const playing = this.queue.pull(outputs[0]![0]!);
    if (playing !== this.playing) {
      this.playing = playing;
      this.port.postMessage(playing);
    }
    return true;
  }
}

scope.registerProcessor("lattice-microphone", Microphone);
scope.registerProcessor("lattice-speaker", Speaker);
