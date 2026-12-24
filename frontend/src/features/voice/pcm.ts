export function toInteger(samples: Float32Array): Int16Array {
  const out = new Int16Array(samples.length);
  samples.forEach((sample, index) => {
    out[index] = Math.round(Math.max(-1, Math.min(1, sample)) * 32767);
  });
  return out;
}

export function toFloat(samples: Int16Array): Float32Array {
  const out = new Float32Array(samples.length);
  samples.forEach((sample, index) => {
    out[index] = sample / 32768;
  });
  return out;
}

export class Framer {
  private frame: Float32Array;
  private filled = 0;

  constructor(size: number, private readonly emit: (frame: Int16Array) => void) {
    this.frame = new Float32Array(size);
  }

  push(samples: Float32Array): void {
    let start = 0;
    while (start < samples.length) {
      const part = samples.subarray(start, start + this.frame.length - this.filled);
      this.frame.set(part, this.filled);
      this.filled += part.length;
      start += part.length;
      if (this.filled === this.frame.length) {
        this.emit(toInteger(this.frame));
        this.filled = 0;
      }
    }
  }
}

export class PlayQueue {
  private parts: Float32Array[] = [];
  private offset = 0;

  push(samples: Float32Array): void {
    this.parts.push(samples);
  }

  clear(): void {
    this.parts = [];
    this.offset = 0;
  }

  pull(out: Float32Array): boolean {
    let filled = 0;
    while (filled < out.length && this.parts[0]) {
      const part = this.parts[0].subarray(this.offset, this.offset + out.length - filled);
      out.set(part, filled);
      filled += part.length;
      this.offset += part.length;
      if (this.offset === this.parts[0].length) {
        this.parts.shift();
        this.offset = 0;
      }
    }
    out.fill(0, filled);
    return filled > 0;
  }
}
