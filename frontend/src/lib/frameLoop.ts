export class FrameLoop {
  private handle = 0;
  private last = -Infinity;
  private wanted = false;
  private stopped = false;

  constructor(
    private draw: (now: number) => void,
    private fps = Infinity,
    private continuous = false,
  ) {
    this.start();
  }

  start() {
    this.stopped = false;
    document.addEventListener("visibilitychange", this.visibility);
    this.schedule();
  }

  setRate(fps: number, continuous: boolean) {
    this.fps = fps;
    this.continuous = continuous;
    this.last = -Infinity;
    this.invalidate();
  }

  invalidate() {
    this.wanted = true;
    this.schedule();
  }

  pause() {
    window.cancelAnimationFrame(this.handle);
    this.handle = 0;
  }

  stop() {
    this.stopped = true;
    this.pause();
    document.removeEventListener("visibilitychange", this.visibility);
  }

  private visibility = () => {
    if (document.hidden) this.pause();
    else this.schedule();
  };

  private schedule() {
    if (this.handle || this.stopped || document.hidden) return;
    if (this.wanted || (this.continuous && this.fps > 0)) this.handle = window.requestAnimationFrame(this.tick);
  }

  private tick = (now: number) => {
    this.handle = 0;
    if (this.stopped) return;
    const interval = this.fps > 0 ? 1000 / this.fps : 0;
    const elapsed = now - this.last;
    // WHY: frame times jitter by about a millisecond, so an exact comparison would drop every other due frame.
    if (elapsed >= interval - 1.5) {
      this.last = elapsed < interval * 2 ? Math.min(now, this.last + interval) : now;
      this.wanted = false;
      this.draw(now);
    }
    this.schedule();
  };
}
