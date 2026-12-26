import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as base from "@/api/base";
import * as api from "@/api/speech";
import { useAppStore } from "@/store/appStore";
import { allModels, FakeNode, FakeSocket, installFakeSound, speechModel, stream, track } from "@/test/fakeSound";
import { fail, ok, renderPage } from "@/test/renderPage";
import { openMicrophone, openSpeaker, readSound, shareSystemSound } from "./audio";
import { choose, localTime, readable, troubleKey } from "./choose";
import { openLink } from "./link";
import { Framer, PlayQueue, toFloat, toInteger } from "./pcm";
import SpeechModels from "./SpeechModels";
import { useVoice, type Voice } from "./useVoice";
import { VoiceControl } from "./VoiceControl";

vi.mock("./sound.worklet.ts?worker&url", () => ({ default: "/worklet.js" }));

let sound: ReturnType<typeof installFakeSound>;
const models = (list = allModels, available = true) => vi.spyOn(api, "listSpeechModels").mockResolvedValue(ok({ available, reason: null, models: list }) as never);

beforeEach(() => {
  sound = installFakeSound();
  useAppStore.setState({ language: "en", workspaceId: null, apiBase: "" } as never);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("samples", () => {
  it("cuts sound into even frames and clips it", () => {
    const frames: Int16Array[] = [];
    const framer = new Framer(2, (frame) => frames.push(frame));
    framer.push(new Float32Array([2, -2, 0]));
    framer.push(new Float32Array([1]));
    expect(frames.map((frame) => [...frame])).toEqual([[32767, -32767], [0, 32767]]);
    expect([...toFloat(new Int16Array([-32768, 0]))]).toEqual([-1, 0]);
    expect([...toInteger(new Float32Array([0.5]))]).toEqual([16384]);
  });

  it("plays across parts and is silent after a cut", () => {
    const queue = new PlayQueue();
    queue.push(new Float32Array([1, 1, 1]));
    queue.push(new Float32Array([0.5]));
    const out = new Float32Array(2);
    expect(queue.pull(out)).toBe(true);
    expect([...out]).toEqual([1, 1]);
    queue.pull(out);
    expect([...out]).toEqual([1, 0.5]);
    queue.push(new Float32Array([1, 1, 1]));
    queue.clear();
    expect(queue.pull(out)).toBe(false);
    expect([...out]).toEqual([0, 0]);
  });

  it("runs both processors on the sound thread", async () => {
    const made: Record<string, new () => { port: { onmessage?: (event: { data: unknown }) => void; postMessage: ReturnType<typeof vi.fn> }; process: (inputs: Float32Array[][], outputs: Float32Array[][]) => boolean }> = {};
    vi.stubGlobal("AudioWorkletProcessor", class { port = { postMessage: vi.fn() }; });
    vi.stubGlobal("registerProcessor", (name: string, processor: never) => { made[name] = processor; });
    await import("./sound.worklet");
    const microphone = new made["lattice-microphone"]!();
    microphone.process([[]], []);
    microphone.process([], []);
    microphone.process([[new Float32Array(160)]], []);
    expect(microphone.port.postMessage).toHaveBeenCalledTimes(1);
    const speaker = new made["lattice-speaker"]!();
    const outputs = [[new Float32Array(4)]];
    speaker.port.onmessage!({ data: new Float32Array(8).fill(1) });
    speaker.process([], outputs);
    speaker.port.onmessage!({ data: null });
    speaker.process([], outputs);
    speaker.process([], outputs);
    expect(speaker.port.postMessage.mock.calls).toEqual([[true], [false]]);
    const [out] = outputs[0]!;
    speaker.port.onmessage!({ data: new Float32Array(8).fill(1) });
    speaker.port.onmessage!({ data: true });
    out!.fill(0);
    speaker.process([], outputs);
    expect([...out!]).toEqual([0, 0, 0, 0]);
    speaker.port.onmessage!({ data: false });
    speaker.process([], outputs);
    expect([...out!]).toEqual([1, 1, 1, 1]);
    speaker.port.onmessage!({ data: true });
    speaker.port.onmessage!({ data: null });
    speaker.port.onmessage!({ data: new Float32Array(4).fill(0.5) });
    speaker.process([], outputs);
    expect([...out!]).toEqual([0.5, 0.5, 0.5, 0.5]);
  });
});

describe("devices", () => {
  it("gives the microphone back when it cannot be used", async () => {
    sound.context.broken = true;
    const used = track();
    sound.media.getUserMedia.mockResolvedValue(stream([used], []));
    await expect(openMicrophone(vi.fn())).rejects.toThrow("worklet");
    expect(used.stop).toHaveBeenCalled();
    expect(sound.context.closed).toBe(1);
  });

  it("drops sound of an older generation", async () => {
    const speaker = await openSpeaker(vi.fn());
    const port = FakeNode.last("lattice-speaker").port;
    speaker.cut(3);
    speaker.play(2, new Int16Array(2));
    expect(port.postMessage).toHaveBeenCalledTimes(1);
    speaker.play(3, new Int16Array(2));
    expect(port.postMessage).toHaveBeenCalledTimes(2);
  });

  it("shares only the sound of a screen", async () => {
    const video = track();
    sound.media.getDisplayMedia.mockResolvedValueOnce(stream([track()], [video]));
    expect((await shareSystemSound()).getTracks()).toHaveLength(1);
    expect(video.stop).toHaveBeenCalled();
    sound.media.getDisplayMedia.mockResolvedValueOnce(stream([], [track()]));
    await expect(shareSystemSound()).rejects.toThrow("no-system-sound");
  });

  it("mixes a file to one channel and names it by its content", async () => {
    const decoded = { duration: 1, length: 2, numberOfChannels: 2, getChannelData: (channel: number) => new Float32Array(channel ? [0, 1] : [1, 1]) };
    vi.stubGlobal("OfflineAudioContext", class { decodeAudioData = async () => decoded; });
    const file = { arrayBuffer: async () => new Uint8Array([1, 2, 3]).buffer } as File;
    const read = await readSound(file);
    expect([...read.samples]).toEqual([16384, 32767]);
    expect(read.digest).toMatch(/^[0-9a-f]{64}$/);
    decoded.duration = 99_999;
    await expect(readSound(file)).rejects.toThrow("too-long");
  });
});

describe("the link", () => {
  it("goes to the application in the chosen workspace", async () => {
    vi.spyOn(base, "apiBase").mockResolvedValue("https://lattice.test");
    useAppStore.setState({ workspaceId: "team 1" } as never);
    expect(await api.speechAddress()).toBe("wss://lattice.test/api/speech/live?workspace_id=team+1");
  });

  it("carries messages and sound both ways", async () => {
    const onSound = vi.fn();
    const link = await openLink({ onEvent: vi.fn(), onSound, onClose: vi.fn() });
    const socket = FakeSocket.last();
    link.sound(2, new Int16Array([1]));
    expect([...(socket.sent[0] as Uint8Array)]).toEqual([2, 1, 0]);
    const message = new ArrayBuffer(10);
    new DataView(message).setBigUint64(0, 7n, true);
    new DataView(message).setInt16(8, 5, true);
    socket.onmessage?.({ data: message });
    expect(onSound.mock.calls[0]![0]).toBe(7);
    expect([...onSound.mock.calls[0]![1]]).toEqual([5]);
    socket.bufferedAmount = 4;
    expect(link.waiting()).toBe(4);
    socket.readyState = 3;
    link.ask({ type: "deafen" });
    expect(socket.sent).toHaveLength(1);
    const quiet = await openLink({ onEvent: vi.fn(), onClose: vi.fn() });
    FakeSocket.last().onmessage?.({ data: message });
    quiet.close();
    expect(FakeSocket.last().closed).toBe(true);
  });
});

describe("choices", () => {
  it("takes the best model that knows the language", () => {
    expect(choose([speechModel({ installed: false })], "ko")).toBeNull();
    expect(choose([speechModel({ languages: ["en"] })], "ko")).toBeNull();
    const small = speechModel({ name: "whisper-small", bytes: 500_000_000 });
    expect(choose([speechModel({}), small], "ko")).toEqual({ activity: "level", recognizer: "whisper-small", synthesizer: null, handsFree: false });
    expect(choose(allModels, "ko")).toEqual({ activity: "vad", recognizer: "whisper-base", synthesizer: "tone", handsFree: true });
  });

  it("reads text without its marks", () => {
    expect(readable("# Title\n- **bold** [link](https://a.test)\n```js\nx\n```\nend")).toBe("Title\nbold link\n \nend");
  });

  it("writes local time with its offset", () => {
    const at = (minutes: number) => localTime({ getTimezoneOffset: () => minutes, getTime: () => Date.UTC(2026, 0, 1) } as Date);
    expect(at(-540)).toBe("2026-01-01T09:00:00+09:00");
    expect(at(210)).toBe("2025-12-31T20:30:00-03:30");
  });

  it("explains what went wrong", () => {
    const named = (name: string) => Object.assign(new Error("x"), { name });
    expect([named("NotAllowedError"), named("NotFoundError"), named("EncodingError"), new Error("too-long"), new Error("no-system-sound"), "?"].map(troubleKey).map((key) => key.split(".").pop()))
      .toEqual(["permission", "device", "file", "long", "system", "start"]);
  });
});

type Props = { streaming: boolean; answer: string | null };
async function talking(list = allModels) {
  models(list);
  const onSay = vi.fn();
  const onInterrupt = vi.fn();
  const hook = renderHook((props: Props) => useVoice({ language: "ko", conversationId: "c1", onSay, onInterrupt, ...props }), { initialProps: { streaming: false, answer: null } as Props });
  await act(() => hook.result.current.start());
  const socket = FakeSocket.last();
  const tell = (event: object) => act(() => socket.tell(event));
  return { ...hook, onSay, onInterrupt, socket, tell };
}

describe("a conversation by voice", () => {
  it("sends what was said and reads the answer aloud", async () => {
    const { result, rerender, onSay, onInterrupt, socket, tell } = await talking();
    expect(result.current.phase).toBe("on");
    expect(socket.asked()[0]).toEqual({ type: "listen", activity: "vad", recognizer: "whisper-base", language: "ko", echo: "system" });
    FakeNode.last("lattice-microphone").port.onmessage?.({ data: new Int16Array([1]) });
    expect(socket.sent).toHaveLength(2);
    const speaker = FakeNode.last("lattice-speaker").port;
    tell({ event: "speech_suspected" });
    expect(speaker.postMessage).toHaveBeenLastCalledWith(true);
    tell({ event: "speech_dismissed" });
    expect(speaker.postMessage).toHaveBeenLastCalledWith(false);
    expect(result.current.hearing).toBe(false);
    expect(onInterrupt).not.toHaveBeenCalled();
    tell({ event: "speech_started", audio_epoch: 1 });
    expect(result.current.hearing).toBe(true);
    expect(onInterrupt).toHaveBeenCalled();
    tell({ event: "partial", stable: "내일 ", tentative: "날씨" });
    expect(result.current.partial).toBe("내일 날씨");
    tell({ event: "speech_ended" });
    rerender({ streaming: true, answer: null });
    tell({ event: "segment", text: " 내일 날씨 ", command: { command: "say" } });
    expect(onSay).not.toHaveBeenCalled();
    rerender({ streaming: false, answer: null });
    expect(onSay).toHaveBeenCalledWith("내일 날씨");
    rerender({ streaming: true, answer: "**맑" });
    rerender({ streaming: false, answer: "**맑음**" });
    expect(socket.asked().pop()).toEqual({ type: "speak", answer: "answer-1", conversation_id: "c1", synthesizer: "tone", text: "맑음", language: "ko", rate: 48_000 });
    act(() => FakeNode.last("lattice-speaker").port.onmessage?.({ data: true }));
    expect(result.current.playing).toBe(true);
    act(() => result.current.hush());
    expect(socket.asked().pop()).toEqual({ type: "silence" });
    tell({ event: "segment", text: "또", command: { command: "say" } });
    rerender({ streaming: true, answer: null });
    rerender({ streaming: false, answer: null });
    expect(socket.asked().pop()).toEqual({ type: "silence" });
  });

  it("stays stopped until the person goes on", async () => {
    const { result, onSay, socket, tell } = await talking();
    tell({ event: "stopped" });
    tell({ event: "segment", text: "멈춰", command: { command: "stop" } });
    tell({ event: "segment", text: " ", command: { command: "say" } });
    expect(result.current.stopped).toBe(true);
    expect(onSay).not.toHaveBeenCalled();
    act(() => result.current.goOn());
    expect(socket.asked().pop()).toEqual({ type: "go_on" });
    tell({ event: "released" });
    expect(result.current.stopped).toBe(false);
  });

  it("tells when what was heard cannot be taken back", async () => {
    const { result, tell } = await talking();
    tell({ event: "hush" });
    tell({ event: "revoke", reason: "silenced", audio_epoch: 1, receipts: [{}] });
    tell({ event: "spoken" });
    expect(result.current.notice).toBeNull();
    tell({ event: "revoke", reason: "scope_revoked", audio_epoch: 2, receipts: [{}] });
    expect(result.current.notice).toBe("voice.disclosed");
    tell({ event: "failed", what: "speak", reason: "x" });
    expect(result.current.notice).toBe("voice.trouble.speak");
    tell({ event: "failed", what: "hearing", reason: "x" });
    expect(result.current.notice).toBe("voice.trouble.hear");
  });

  it.each([
    [{ event: "failed", what: "listen", reason: "x" }, "voice.trouble.start"],
    [{ event: "deafened", reason: "stopped by a person" }, "voice.deafened"],
    [{ event: "ended", unexpected: true }, "voice.trouble.ended"],
    [{ event: "ended", unexpected: false }, null],
  ])("ends with the speech process", async (event, notice) => {
    const { result, socket, tell } = await talking();
    tell(event);
    expect(result.current).toMatchObject({ phase: "off", notice });
    expect(socket.closed).toBe(true);
  });

  it("ends when the connection is lost and does nothing afterwards", async () => {
    const { result, socket } = await talking([allModels[0]!]);
    expect(socket.asked()[0]).toMatchObject({ activity: "level", echo: "push_to_talk" });
    act(() => result.current.hold(true));
    expect(socket.asked().pop()).toEqual({ type: "talk_key", down: true });
    act(() => socket.onclose?.());
    expect(result.current.notice).toBe("voice.trouble.ended");
    act(() => { result.current.hold(true); result.current.goOn(); result.current.hush(); result.current.end(); });
    expect(socket.asked()).toHaveLength(2);
  });

  it("asks for a model first", async () => {
    const { result } = await talking([]);
    expect(result.current.phase).toBe("setup");
    models([], false);
    await act(() => result.current.start());
    expect(result.current.phase).toBe("setup");
  });

  it("explains why the microphone did not open", async () => {
    sound.media.getUserMedia.mockRejectedValue(Object.assign(new Error("no"), { name: "NotAllowedError" }));
    const { result } = await talking();
    expect(result.current).toMatchObject({ phase: "off", notice: "voice.trouble.permission" });
    expect(FakeSocket.last().closed).toBe(true);
  });

  it("gives everything back when it is ended while it starts", async () => {
    models();
    const { result } = renderHook(() => useVoice({ language: "ko", conversationId: null, streaming: false, answer: null, onSay: vi.fn(), onInterrupt: vi.fn() }));
    let started: Promise<void>;
    act(() => { started = result.current.start(); result.current.end(); });
    await act(() => started);
    expect(FakeSocket.all).toHaveLength(0);
    let allow: (value: ReturnType<typeof stream>) => void = () => undefined;
    sound.media.getUserMedia.mockReturnValue(new Promise((resolve) => { allow = resolve; }));
    act(() => { started = result.current.start(); });
    await waitFor(() => expect(sound.media.getUserMedia).toHaveBeenCalled());
    act(() => result.current.end());
    allow(stream());
    await act(() => started);
    expect(result.current).toMatchObject({ phase: "off", notice: null });
    expect(FakeSocket.last().closed).toBe(true);
  });
});

const voice = (change: Partial<Voice>): Voice => ({
  phase: "on", handsFree: true, hearing: false, playing: false, stopped: false, stable: "", partial: "", reading: null, notice: null,
  start: vi.fn(async () => undefined), end: vi.fn(), hold: vi.fn(), goOn: vi.fn(), hush: vi.fn(), tell: vi.fn(), ...change,
});

describe("the voice button", () => {
  it("shows what happens", () => {
    const said = (change: Partial<Voice>) => {
      const { unmount } = render(<VoiceControl language="en" voice={voice(change)} />);
      const text = screen.getByRole("status").textContent;
      unmount();
      return text;
    };
    expect(said({ phase: "starting" })).toBe("Getting ready.");
    expect(said({ stopped: true })).toContain("Stopped");
    expect(said({ hearing: true })).toBe("Listening to you.");
    expect(said({ playing: true })).toContain("synthetic voice");
    expect(said({})).toBe("Go ahead and speak.");
    expect(said({ handsFree: false })).toContain("Hold");
  });

  it("is held by pointer and by keyboard", () => {
    const own = voice({ handsFree: false, playing: true, stopped: true, partial: "hello", notice: "voice.disclosed" });
    render(<VoiceControl language="en" voice={own} />);
    const hold = screen.getByRole("button", { name: "Hold to talk" });
    fireEvent.pointerDown(hold);
    fireEvent.pointerUp(hold);
    fireEvent.pointerCancel(hold);
    fireEvent.pointerLeave(hold);
    fireEvent.keyDown(hold, { key: " " });
    fireEvent.keyDown(hold, { key: " ", repeat: true });
    fireEvent.keyDown(hold, { key: "a" });
    fireEvent.keyUp(hold, { key: "a" });
    fireEvent.keyUp(hold, { key: " " });
    fireEvent.blur(hold);
    expect(vi.mocked(own.hold).mock.calls.flat()).toEqual([true, false, false, false, true, false, false]);
    fireEvent.click(screen.getByRole("button", { name: "Stop reading" }));
    fireEvent.click(screen.getByRole("button", { name: "Go on" }));
    fireEvent.click(screen.getByRole("button", { name: "Turn voice off" }));
    expect([own.hush, own.goOn, own.end].every((called) => vi.mocked(called).mock.calls.length === 1)).toBe(true);
    expect(screen.getByRole("alert").textContent).toContain("cannot be taken back");
  });

  it("starts, and offers models when there are none", async () => {
    const own = voice({ phase: "off" });
    const { unmount } = render(<VoiceControl language="en" voice={own} />);
    fireEvent.click(screen.getByRole("button", { name: "Talk" }));
    expect(own.start).toHaveBeenCalled();
    unmount();
    models([], false);
    renderPage(<VoiceControl language="en" voice={voice({ phase: "setup" })} />, { language: "en" });
    expect(await screen.findByText("Voice is not available on this computer.")).toBeTruthy();
  });
});

describe("speech models", () => {
  it("keeps models for packs apart and shows a pack only its own", async () => {
    const cleaner = speechModel({ name: "cleaner", title: "Cleaner", kind: "pack", tasks: ["speech-enhancement"], installed: false });
    const untold = speechModel({ name: "untold", title: "Untold", kind: "pack", installed: false });
    delete (untold as { tasks?: string[] }).tasks;
    models([...allModels, cleaner, untold]);
    const voice = renderPage(<SpeechModels />);
    await screen.findByRole("region", { name: "음성 모델" });
    expect(screen.queryByText("Cleaner")).toBeNull();
    voice.unmount();
    const own = renderPage(<SpeechModels tasks={["speech-enhancement"]} />);
    const region = await screen.findByRole("region", { name: "이 팩에 필요한 모델" });
    expect(region.querySelectorAll("li")).toHaveLength(1);
    expect(screen.getByText("Cleaner")).toBeTruthy();
    own.unmount();
    renderPage(<SpeechModels tasks={["other"]} />);
    await waitFor(() => expect(api.listSpeechModels).toHaveBeenCalledTimes(3));
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(screen.queryByRole("region")).toBeNull();
  });

  it("asks before a download and shows the terms", async () => {
    models([speechModel({ installed: false }), speechModel({ name: "tone", title: "Tone", kind: "synthesis", installed: false, notice: "Synthetic voice terms.", error: "broken file" })]);
    const install = vi.spyOn(api, "installSpeechModel").mockResolvedValueOnce(fail("no space", {}) as never).mockResolvedValue(ok({}) as never);
    renderPage(<SpeechModels />, { language: "en" });
    fireEvent.click(await screen.findByRole("button", { name: "Install Whisper Base" }));
    expect(screen.getByText("Downloads 148 MB from https://models.test.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.click(screen.getByRole("button", { name: "Install Whisper Base" }));
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(await screen.findByText("no space")).toBeTruthy();
    expect(screen.getByText("broken file")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Install Tone" }));
    expect(screen.getByText("Synthetic voice terms.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Agree and download" }));
    await waitFor(() => expect(install).toHaveBeenLastCalledWith("tone", true));
  });

  it("shows progress and removes", async () => {
    models([speechModel({ installed: false, installing: 10 }), speechModel({ name: "small", title: "Small" })]);
    const remove = vi.spyOn(api, "removeSpeechModel").mockResolvedValue(fail("", {}) as never);
    renderPage(<SpeechModels />, { language: "en" });
    expect((await screen.findByRole<HTMLProgressElement>("progressbar")).value).toBe(10);
    fireEvent.click(screen.getByRole("button", { name: "Remove Small" }));
    expect(await screen.findByText("The request failed.")).toBeTruthy();
    expect(remove).toHaveBeenCalledWith("small");
  });
});

it("calls the speech routes", async () => {
  const get = vi.spyOn(base, "get").mockResolvedValue(ok({}) as never);
  const post = vi.spyOn(base, "post").mockResolvedValue(ok({}) as never);
  const del = vi.spyOn(base, "del").mockResolvedValue(ok({}) as never);
  await Promise.all([api.listSpeechModels(), api.installSpeechModel("a b", true), api.removeSpeechModel("a"), api.listMeetings(), api.readMeeting("m"), api.removeMeeting("m"), api.keepMeeting("m", ["x"])]);
  expect(get.mock.calls.map(([path]) => path)).toEqual(["/api/speech/models", "/api/speech/meetings", "/api/speech/meetings/m"]);
  expect(post.mock.calls.map(([path, body]) => [path, body])).toEqual([["/api/speech/models/a%20b", { notice_seen: true }], ["/api/speech/meetings/m/graph", { actions: ["x"] }]]);
  expect(del.mock.calls.map(([path]) => path)).toEqual(["/api/speech/models/a", "/api/speech/meetings/m"]);
});
