import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/api/packs";
import type { Pack } from "@/api/packs";
import { latticeApi } from "@/api/client";
import { useAppStore } from "@/store/appStore";
import { fail, ok, renderPage } from "@/test/renderPage";
import { HandMoves } from "./HandMoves";
import { askLab, noteLabs, useLabs } from "./labs";
import LabsHost from "./LabsHost";

const lab = (id: string, change: Partial<Pack> = {}) => ({ manifest: { id }, installed: true, enabled: true, agreed: true, problem: null, ...change }) as Pack;
const packs = (...list: Pack[]) => vi.spyOn(api, "listPacks").mockResolvedValue(ok({ packs: list }) as never);
const minute = (count = 1) => act(async () => { await vi.advanceTimersByTimeAsync(count * 60_000 + 100); });

type Asked = { action: string; input: Record<string, unknown> };
function answers(answer: (asked: Asked) => unknown) {
  const asked: Asked[] = [];
  vi.spyOn(api, "startPack").mockImplementation(async (_id, order) => {
    asked.push(order as Asked);
    return ok({ run: String(asked.length - 1) }) as never;
  });
  vi.spyOn(api, "getPackRun").mockImplementation(async (id) =>
    ok({ run: { status: "done", result: { output: answer(asked[Number(id)]!) } }, questions: [] }) as never);
  return asked;
}

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  useLabs.setState({ on: [] });
  window.location.hash = "/brain";
  useAppStore.setState({ language: "en", workspaceId: null } as never);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("remembers only the experiments that are on", () => {
  noteLabs([lab("ambient-proactive"), lab("hand-gesture-cmd", { enabled: false }), lab("ledger")]);
  expect(useLabs.getState().on).toEqual(["ambient-proactive"]);
  expect(localStorage.getItem("lattice.labs")).toBe("ambient-proactive");
  noteLabs([lab("ambient-proactive", { problem: "broken" })]);
  expect(useLabs.getState().on).toEqual([]);
  expect(localStorage.getItem("lattice.labs")).toBeNull();
});

it("works without the storage of the browser", async () => {
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
  vi.resetModules();
  const again = await import("./labs");
  expect(again.useLabs.getState().on).toEqual([]);
  again.noteLabs([lab("ambient-proactive")]);
  expect(again.useLabs.getState().on).toEqual(["ambient-proactive"]);
});

it("gives nothing when a run ends without a result", async () => {
  vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "r" }) as never);
  vi.spyOn(api, "getPackRun").mockResolvedValue(ok({ run: { status: "done", result: null }, questions: [] }) as never);
  await expect(askLab("ambient-proactive", "consider", {})).resolves.toBeNull();
});

it("gives nothing when a run fails or never ends", async () => {
  vi.spyOn(api, "startPack").mockResolvedValueOnce(fail("no", { run: "" }) as never).mockResolvedValue(ok({ run: "r" }) as never);
  const seen = vi.spyOn(api, "getPackRun").mockResolvedValueOnce(ok({ run: { status: "failed" }, questions: [] }) as never);
  await expect(askLab("ambient-proactive", "consider", {})).resolves.toBeNull();
  await expect(askLab("ambient-proactive", "consider", {})).resolves.toBeNull();
  seen.mockResolvedValue(ok({ run: { status: "running" }, questions: [] }) as never);
  const endless = askLab("ambient-proactive", "consider", {});
  await vi.advanceTimersByTimeAsync(11_000);
  await expect(endless).resolves.toBeNull();
});

describe("the quiet card", () => {
  const briefing = (review: number, suggestions = 0) =>
    vi.spyOn(latticeApi, "commandBriefing").mockResolvedValue(ok({ sections: { review: { pending: review }, suggestions: { count: suggestions } }, quick_actions: [] }) as never);
  const open = async () => {
    useLabs.setState({ on: ["ambient-proactive"] });
    packs(lab("ambient-proactive"));
    renderPage(<LabsHost language="en" />);
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
  };

  it("asks the pack with what happened and opens what waits", async () => {
    const asked = answers(({ action }) => action === "consider" ? { card: { number: 4, id: "review", kind: "review" } } : { kept: true });
    await open();
    briefing(3);
    fireEvent.keyDown(window, { key: "a" });
    fireEvent.pointerDown(window);
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    await minute();
    expect(asked[0]!.action).toBe("consider");
    expect(asked[0]!.input).toMatchObject({ activity: [{ inputs: 2, switches: 1 }], candidates: [{ id: "review", kind: "review" }] });
    const card = screen.getByRole("status", { name: "Quiet suggestion" });
    expect(card.textContent).toContain("3 items are waiting for your review");
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(window.location.hash).toBe("#/review");
    expect(asked.at(-1)).toMatchObject({ action: "answer", input: { number: 4, opened: true } });
    expect(screen.queryByRole("button", { name: "Show" })).toBeNull();
  });

  it("goes by itself, and a no is kept", async () => {
    const asked = answers(() => ({ card: { number: 0, id: "suggestions", kind: "suggestions" } }));
    await open();
    briefing(0, 2);
    fireEvent.pointerDown(window);
    await minute();
    expect(screen.getByText("2 automations may be useful to you")).toBeTruthy();
    await minute();
    expect(screen.queryByRole("status")).toBeNull();
    expect(asked).toHaveLength(1);
    await minute();
    fireEvent.click(screen.getByRole("button", { name: "Not now" }));
    expect(asked.at(-1)!.input).toEqual({ number: 0, opened: false });
    expect(window.location.hash).toBe("#/brain");
  });

  it("does nothing while nobody looks, nothing waits or the pack says no", async () => {
    const asked = answers(() => ({ card: null }));
    await open();
    const waits = briefing(0);
    await minute();
    expect(waits).not.toHaveBeenCalled();
    fireEvent.pointerDown(window);
    vi.mocked(document.hasFocus).mockReturnValue(false);
    await minute();
    expect(waits).not.toHaveBeenCalled();
    vi.mocked(document.hasFocus).mockReturnValue(true);
    await minute();
    expect(waits).toHaveBeenCalledTimes(1);
    expect(asked).toHaveLength(0);
    briefing(1);
    await minute(6);
    expect(asked.length).toBeGreaterThan(0);
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("stays quiet when what waits cannot be read, and asks again later", async () => {
    const asked = answers(() => ({ card: { number: 1, id: "new", kind: "new" } }));
    await open();
    const waits = vi.spyOn(latticeApi, "commandBriefing").mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(fail("down", {}) as never);
    fireEvent.pointerDown(window);
    await minute(2);
    expect(waits).toHaveBeenCalledTimes(2);
    expect(asked).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "Show" })).toBeNull();
  });

  it("opens the chat for a kind of card it does not know", async () => {
    answers(({ action }) => action === "consider" ? { card: { number: 1, id: "new", kind: "new" } } : {});
    await open();
    briefing(1);
    window.location.hash = "/settings";
    fireEvent.pointerDown(window);
    await minute();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(window.location.hash).toBe("#/brain");
  });

  it("stops when the pack was turned off elsewhere", async () => {
    useLabs.setState({ on: ["ambient-proactive"] });
    packs(lab("ambient-proactive", { enabled: false }));
    const { container } = renderPage(<LabsHost language="en" />);
    await act(async () => { await vi.advanceTimersByTimeAsync(10); });
    expect(useLabs.getState().on).toEqual([]);
    expect(container.querySelector("section")).toBeNull();
  });
});

describe("hand movements", () => {
  let shade = 0;
  const stopped = vi.fn();
  const track = { stop: stopped, addEventListener: vi.fn() };
  const camera = vi.fn();
  const run = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

  beforeEach(() => {
    shade = 0;
    stopped.mockClear();
    camera.mockReset().mockResolvedValue({ getTracks: () => [track], getVideoTracks: () => [track] });
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { mediaDevices: { getUserMedia: camera } }));
    vi.spyOn(HTMLVideoElement.prototype, "videoWidth", "get").mockReturnValue(320);
    vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      drawImage: vi.fn(),
      getImageData: () => ({ data: new Uint8ClampedArray(96 * 72 * 4).fill((shade += 9) % 250) }),
    } as never);
  });
  const start = async () => {
    fireEvent.click(screen.getByRole("button", { name: "Turn the camera on" }));
    await run(0);
  };

  it("turns pages, scrolls and lets a still hand end it", async () => {
    const movements = ["right", "left", "left", "down", "hold"];
    const scrolled = vi.fn();
    Object.assign(document.documentElement, { scrollBy: scrolled });
    const asked = answers(() => ({ movement: movements.shift() ?? null }));
    render(<HandMoves language="en" />);
    expect(camera).not.toHaveBeenCalled();
    await start();
    expect(camera.mock.calls[0]![0]).toMatchObject({ audio: false });
    await run(1_000);
    expect(window.location.hash).toBe("#/capture");
    expect(screen.getByRole("status").textContent).toBe("Went to the next page");
    expect(atob(asked[0]!.input.pictures as string)).toHaveLength(96 * 72 * 3 * 8);
    await run(2_300);
    expect(window.location.hash).toBe("#/brain");
    await run(2_300);
    expect(window.location.hash).toBe("#/settings");
    await run(2_300);
    expect(scrolled).toHaveBeenCalledTimes(1);
    expect(stopped).not.toHaveBeenCalled();
    await run(2_300);
    expect(stopped).toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toBe("Your hand stood still, so the camera is off");
    const before = asked.length;
    await run(5_000);
    expect(asked).toHaveLength(before);
  });

  it("does not ask again about a picture that stays empty", async () => {
    vi.mocked(HTMLCanvasElement.prototype.getContext).mockReturnValue({
      drawImage: vi.fn(), getImageData: () => ({ data: new Uint8ClampedArray(96 * 72 * 4).fill(50) }),
    } as never);
    const asked = answers(() => ({ movement: null }));
    render(<HandMoves language="en" />);
    await start();
    await run(10_000);
    expect(asked).toHaveLength(1);
  });

  it("turns the camera off with the button, when the page is hidden and when it leaves", async () => {
    answers(() => ({ movement: null }));
    const { unmount } = render(<HandMoves language="en" />);
    await start();
    fireEvent.click(screen.getByRole("button", { name: "Turn the camera off" }));
    expect(stopped).toHaveBeenCalledTimes(1);
    await start();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    expect(stopped).toHaveBeenCalledTimes(2);
    hidden.mockReturnValue(false);
    await start();
    unmount();
    expect(stopped).toHaveBeenCalledTimes(3);
  });

  it("appears once its pack is on", async () => {
    useLabs.setState({ on: ["hand-gesture-cmd"] });
    packs(lab("hand-gesture-cmd"));
    renderPage(<LabsHost language="en" />);
    await run(10);
    expect(screen.getByRole("button", { name: "Turn the camera on" })).toBeTruthy();
    expect(camera).not.toHaveBeenCalled();
  });

  it("waits for the first picture and goes on after a question that failed", async () => {
    const width = vi.spyOn(HTMLVideoElement.prototype, "videoWidth", "get").mockReturnValue(0);
    vi.mocked(HTMLMediaElement.prototype.play).mockRejectedValue(new Error("not allowed"));
    const asked = vi.spyOn(api, "startPack").mockRejectedValue(new Error("offline"));
    render(<HandMoves language="en" />);
    await start();
    await run(2_000);
    expect(asked).not.toHaveBeenCalled();
    width.mockReturnValue(320);
    await run(2_000);
    expect(asked.mock.calls.length).toBeGreaterThan(1);
    fireEvent(document, new Event("visibilitychange"));
    expect(stopped).not.toHaveBeenCalled();
  });

  it("does nothing with an answer that comes after it was turned off", async () => {
    let answer: (value: unknown) => void = () => undefined;
    vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "r" }) as never);
    vi.spyOn(api, "getPackRun").mockImplementation(() => new Promise((resolve) => { answer = resolve as never; }));
    render(<HandMoves language="en" />);
    await start();
    await run(1_000);
    fireEvent.click(screen.getByRole("button", { name: "Turn the camera off" }));
    await act(async () => answer(ok({ run: { status: "done", result: { output: { movement: "right" } } }, questions: [] })));
    expect(window.location.hash).toBe("#/brain");
  });

  it("lets go of a camera that opens or is refused after it left", async () => {
    let opened: (value: unknown) => void = () => undefined;
    let refused: (error: Error) => void = () => undefined;
    camera.mockImplementationOnce(() => new Promise((resolve) => { opened = resolve; })).mockImplementationOnce(() => new Promise((_, reject) => { refused = reject; }));
    const first = render(<HandMoves language="en" />);
    await start();
    first.unmount();
    await act(async () => opened({ getTracks: () => [track], getVideoTracks: () => [track] }));
    expect(stopped).toHaveBeenCalledTimes(1);
    const second = render(<HandMoves language="en" />);
    await start();
    second.unmount();
    await act(async () => refused(new Error("no")));
    expect(stopped).toHaveBeenCalledTimes(1);
  });

  it("says when the camera is refused", async () => {
    camera.mockRejectedValue(new Error("no"));
    render(<HandMoves language="en" />);
    await start();
    expect(screen.getByRole("status").textContent).toContain("could not be turned on");
  });
});
