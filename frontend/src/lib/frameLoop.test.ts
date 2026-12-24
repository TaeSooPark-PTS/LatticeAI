import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { FrameLoop } from "./frameLoop";

let queue: Map<number, FrameRequestCallback>;
let requests = 0;
let now = 0;
let hidden = false;

const step = (ms: number) => {
  now += ms;
  const due = [...queue.values()];
  queue.clear();
  due.forEach((callback) => callback(now));
};
const setHidden = (value: boolean) => {
  hidden = value;
  document.dispatchEvent(new Event("visibilitychange"));
};

beforeEach(() => {
  queue = new Map();
  requests = 0;
  now = 0;
  hidden = false;
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
    requests += 1;
    queue.set(requests, callback);
    return requests;
  });
  vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => { queue.delete(id); });
});
afterEach(() => vi.restoreAllMocks());

it("draws once per change and then stays idle", () => {
  const draw = vi.fn();
  const loop = new FrameLoop(draw);
  expect(requests).toBe(0);
  loop.invalidate();
  loop.invalidate();
  step(8);
  step(8);
  expect(draw).toHaveBeenCalledTimes(1);
  expect(requests).toBe(1);
  loop.stop();
  loop.invalidate();
  expect(queue.size).toBe(0);
});

it.each([[15, 8.33], [30, 16.67], [30, 8.33], [60, 16.67], [60, 8.33], [60, 5]])("holds %i FPS on a %f ms display", (fps, period) => {
  const draw = vi.fn();
  const loop = new FrameLoop(draw, fps, true);
  loop.setRate(fps, true);
  for (let time = 0; time < 2000; time += period) step(period);
  expect(draw.mock.calls.length / 2).toBeGreaterThan(fps * 0.95);
  expect(draw.mock.calls.length / 2).toBeLessThanOrEqual(fps * 1.05);
  loop.stop();
});

it("keeps a still picture at 0 FPS and still answers a change", () => {
  const draw = vi.fn();
  const loop = new FrameLoop(draw, 60, true);
  loop.setRate(0, true);
  step(8);
  step(8);
  expect(draw).toHaveBeenCalledTimes(1);
  expect(queue.size).toBe(0);
  loop.invalidate();
  step(8);
  expect(draw).toHaveBeenCalledTimes(2);
  loop.stop();
});

it("requests no frame while the tab is hidden and resumes afterwards", () => {
  const draw = vi.fn();
  const loop = new FrameLoop(draw, 60, true);
  loop.invalidate();
  step(17);
  setHidden(true);
  const before = requests;
  expect(queue.size).toBe(0);
  loop.invalidate();
  loop.setRate(30, true);
  step(1000);
  expect(requests).toBe(before);
  expect(draw).toHaveBeenCalledTimes(1);
  setHidden(false);
  step(17);
  expect(draw).toHaveBeenCalledTimes(2);
  loop.stop();
  setHidden(true);
  setHidden(false);
  expect(queue.size).toBe(0);
});
