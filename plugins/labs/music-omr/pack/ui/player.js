const MusicPlayer = (() => {
  const AHEAD = 0.4;
  const LOUD = 0.16;

  const pitch = (key) => 440 * 2 ** ((key - 69) / 12);

  function first(sounds, quarter) {
    let [low, high] = [0, sounds.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (sounds[middle][0] < quarter) low = middle + 1;
      else high = middle;
    }
    return low;
  }

  class Player {
    constructor(context, sounds, end) {
      Object.assign(this, { context, sounds, end, playing: false, next: 0, from: 0, begun: 0, speed: 80, voices: new Set() });
      this.out = context.createGain();
      this.out.gain.value = LOUD;
      this.out.connect(context.destination);
    }

    now() {
      if (!this.playing) return this.from;
      return this.from + (Math.max(0, this.context.currentTime - this.begun) * this.speed) / 60;
    }

    start(quarter, speed) {
      this.stop();
      Object.assign(this, { from: quarter, speed, begun: this.context.currentTime + 0.06, next: first(this.sounds, quarter), playing: true });
      this.fill();
    }

    stop() {
      this.from = this.now();
      this.playing = false;
      for (const voice of this.voices) voice.stop();
      this.voices.clear();
    }

    fill() {
      const seconds = (quarter) => this.begun + ((quarter - this.from) * 60) / this.speed;
      while (this.next < this.sounds.length && seconds(this.sounds[this.next][0]) < this.context.currentTime + AHEAD) {
        const [start, long, key] = this.sounds[this.next];
        this.next += 1;
        this.ring(pitch(key), seconds(start), Math.max(0.05, (long * 60) / this.speed));
      }
    }

    ring(tone, at, long) {
      const voice = this.context.createOscillator();
      const loud = this.context.createGain();
      voice.type = "triangle";
      voice.frequency.value = tone;
      loud.gain.setValueAtTime(0, at);
      loud.gain.linearRampToValueAtTime(1, at + 0.012);
      loud.gain.setTargetAtTime(0.45, at + 0.012, 0.18);
      loud.gain.setTargetAtTime(0, at + long * 0.92, 0.04);
      voice.connect(loud);
      loud.connect(this.out);
      voice.start(at);
      voice.stop(at + long + 0.25);
      voice.onended = () => this.voices.delete(voice);
      this.voices.add(voice);
    }
  }

  const sounding = (sounds, quarter) => sounds.filter(([start, long]) => start <= quarter && quarter < start + long);

  function playedBar(played, quarter) {
    let found = -1;
    played.forEach(([, start], index) => { if (start <= quarter + 1e-6) found = index; });
    return found;
  }

  function barAt(bars, page, x, y) {
    return bars.findIndex(({ page: own, place }) => own === page && x >= place[0] && x <= place[2] && y >= place[1] - 40 && y <= place[3] + 40);
  }

  return { Player, first, pitch, sounding, playedBar, barAt };
})();
