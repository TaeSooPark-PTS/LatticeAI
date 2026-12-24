import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/api/speech";
import type { Meeting, MeetingAction, MeetingNotes, Segment } from "@/api/speech";
import { useAppStore } from "@/store/appStore";
import { allModels, FakeNode, FakeSocket, installFakeSound, stream, track } from "@/test/fakeSound";
import { fail, ok, renderPage } from "@/test/renderPage";
import * as audio from "./audio";
import { startMeeting } from "./meetingRun";
import MeetingsPanel, { ownerName } from "./MeetingsPanel";

vi.mock("./sound.worklet.ts?worker&url", () => ({ default: "/worklet.js" }));

const segment = (change: Partial<Segment> = {}): Segment => ({ key: "s1", source: "microphone", start_ms: 61_000, end_ms: 62_000, text: "I will send it.", ...change });
const meeting = (change: Partial<Meeting> = {}): Meeting => ({ id: "m1", title: "Weekly", started_at: "2026-12-24T10:00:00+09:00", ended: true, in_graph: false, segments: 1, updated_at: "", ...change });
const action = (change: Partial<MeetingAction> = {}): MeetingAction => ({ id: "a1", text: "Send it", owner: { kind: "speaker" }, due: { said: "tomorrow", on: "2026-12-25" }, evidence: [{ segment: "s1", source: "microphone", start_ms: 61_000, end_ms: 62_000 }], ...change });
const models = (list = allModels, available = true) => vi.spyOn(api, "listSpeechModels").mockResolvedValue(ok({ available, reason: null, models: list }) as never);
const listed = (...meetings: Meeting[]) => vi.spyOn(api, "listMeetings").mockResolvedValue(ok({ meetings }) as never);
const file = () => new File(["x"], "call.wav", { type: "audio/wav", lastModified: 0 });

let media: ReturnType<typeof installFakeSound>["media"];
beforeEach(() => {
  media = installFakeSound().media;
  useAppStore.setState({ language: "en", workspaceId: null, apiBase: "" } as never);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("hearing a meeting", () => {
  const handlers = () => ({ onSegment: vi.fn(), onProgress: vi.fn(), onEnd: vi.fn() });

  it("hears the microphone and the shared screen apart", async () => {
    models();
    const told = handlers();
    const run = await startMeeting({ title: "Weekly", language: "ko", system: true }, told);
    const socket = FakeSocket.last();
    expect(socket.asked()[0]).toMatchObject({ type: "meeting_start", id: run!.id, title: "Weekly", activity: "vad", recognizer: "whisper-base", language: "ko" });
    const nodes = FakeNode.all.filter((node) => node.name === "lattice-microphone");
    nodes.forEach((node) => node.port.onmessage?.({ data: new Int16Array([1]) }));
    expect(socket.sent.slice(1).map((message) => (message as Uint8Array)[0])).toEqual([1, 2]);
    socket.tell({ event: "meeting_segment", meeting: "m", segment: segment() });
    socket.tell({ event: "done", what: "meeting_start" });
    run!.end();
    expect(socket.asked().pop()).toEqual({ type: "meeting_end" });
    socket.tell({ event: "meeting_ended", written: { failed: 0 } });
    socket.tell({ event: "ended", unexpected: false });
    expect(told.onSegment).toHaveBeenCalledTimes(1);
    expect(told.onEnd.mock.calls).toEqual([[null]]);
    expect(socket.closed).toBe(true);
  });

  it.each([
    [{ event: "meeting_ended", written: { failed: 2 } }, "voice.trouble.partly"],
    [{ event: "failed", what: "meeting", reason: "x" }, "voice.trouble.meeting"],
    [{ event: "ended", unexpected: true }, "voice.trouble.ended"],
  ])("tells how it ended", async (event, trouble) => {
    models();
    const told = handlers();
    await startMeeting({ title: "Weekly", language: "ko" }, told);
    FakeSocket.last().tell(event);
    expect(told.onEnd).toHaveBeenCalledWith(trouble);
  });

  it("sends a recording at the pace that it is taken", async () => {
    models();
    vi.spyOn(audio, "readSound").mockResolvedValue({ digest: "ab".repeat(32), samples: new Int16Array(4_000) });
    const told = handlers();
    FakeSocket.waiting = 1_000_000;
    const run = await startMeeting({ title: "Call", language: "ko", file: file() }, told);
    const socket = FakeSocket.last();
    expect(run!.id).toBe(`file-${"ab".repeat(20)}`);
    expect(socket.asked()).toHaveLength(1);
    socket.bufferedAmount = 0;
    await waitFor(() => expect(socket.asked().pop()).toEqual({ type: "meeting_end" }));
    expect(socket.sent.filter((message) => typeof message !== "string")).toHaveLength(3);
    expect(told.onProgress).toHaveBeenLastCalledWith(1);
  });

  it("gives back a microphone that opened too late", async () => {
    models();
    const used = track();
    media.getUserMedia.mockImplementation(async () => {
      FakeSocket.last().tell({ event: "failed", what: "meeting_start", reason: "x" });
      return stream([used], []);
    });
    const told = handlers();
    await startMeeting({ title: "Weekly", language: "ko" }, told);
    expect(used.stop).toHaveBeenCalled();
    expect(told.onEnd.mock.calls).toEqual([["voice.trouble.meeting"]]);
  });

  it("ends when the connection is lost or was never there", async () => {
    models();
    const told = handlers();
    await startMeeting({ title: "Weekly", language: "ko" }, told);
    FakeSocket.last().onclose?.();
    expect(told.onEnd).toHaveBeenCalledWith("voice.trouble.ended");
    FakeSocket.refuse = true;
    const refused = handlers();
    expect(await startMeeting({ title: "Weekly", language: "ko" }, refused)).toBeNull();
    expect(refused.onEnd).toHaveBeenCalledWith("voice.trouble.start");
    models([], false);
    const missing = handlers();
    expect(await startMeeting({ title: "Weekly", language: "ko" }, missing)).toBeNull();
    expect(missing.onEnd).toHaveBeenCalledWith("voice.trouble.models");
  });
});

describe("the meeting page", () => {
  it("shows what is written down, live", async () => {
    models();
    listed();
    renderPage(<MeetingsPanel />, { language: "en" });
    expect(await screen.findByText("There are no meeting notes yet.")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Also write down the sound of a shared screen"));
    fireEvent.change(screen.getByLabelText("Meeting name"), { target: { value: "Weekly" } });
    fireEvent.click(screen.getByRole("button", { name: "Start notes" }));
    await waitFor(() => expect(FakeSocket.last()?.asked()).toHaveLength(1));
    const socket = FakeSocket.last();
    expect(socket.asked()[0]).toMatchObject({ title: "Weekly" });
    await waitFor(() => expect(FakeNode.all).toHaveLength(2));
    await act(async () => undefined);
    act(() => {
      socket.tell({ event: "meeting_segment", meeting: "m", segment: segment() });
      socket.tell({ event: "meeting_segment", meeting: "m", segment: segment({ text: "I will send it now." }) });
      socket.tell({ event: "meeting_segment", meeting: "m", segment: segment({ source: "system", start_ms: 1_000, text: "Fine." }) });
    });
    const lines = within(screen.getByRole("list", { name: "Transcript" })).getAllByRole("listitem").map((line) => line.textContent);
    expect(lines).toEqual(["0:01Shared sound Fine.", "1:01 I will send it now."]);
    fireEvent.click(screen.getByRole("button", { name: "End notes" }));
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Finishing" }).disabled).toBe(true);
    expect(socket.asked().pop()).toEqual({ type: "meeting_end" });
    act(() => socket.tell({ event: "meeting_ended", written: { failed: 1 } }));
    expect(screen.getByRole("alert").textContent).toBe("Parts of the meeting could not be written down.");
  });

  it("makes notes from a recording", async () => {
    models();
    listed();
    vi.spyOn(audio, "readSound").mockResolvedValue({ digest: "cd".repeat(32), samples: new Int16Array(1_600) });
    const { container } = renderPage(<MeetingsPanel />, { language: "en" });
    const input = container.querySelector<HTMLInputElement>("input[type=file]")!;
    fireEvent.change(input, { target: { files: [] } });
    fireEvent.change(input, { target: { files: [file()] } });
    await waitFor(() => expect(FakeSocket.last()?.asked()).toHaveLength(2));
    expect(FakeSocket.last().asked()[0]).toMatchObject({ title: "call.wav" });
    expect(screen.getByRole("progressbar")).toBeTruthy();
  });

  it("offers models when there are none", async () => {
    models([], false);
    listed();
    renderPage(<MeetingsPanel />, { language: "en" });
    fireEvent.click(screen.getByRole("button", { name: "Start notes" }));
    expect(await screen.findByText("Install a speech recognition model first.")).toBeTruthy();
    expect(await screen.findByText("Voice is not available on this computer.")).toBeTruthy();
  });

  it("shows the evidence and keeps the chosen actions", async () => {
    listed(meeting());
    const notes: MeetingNotes = { meeting: meeting(), segments: [segment(), segment({ key: "s2", text: "Bye." })], actions: [action(), action({ id: "a2", text: "Call Kim", owner: null, due: { said: "soon", on: null }, evidence: [] }), action({ id: "a3", text: "Rest", owner: { kind: "person", name: "Kim" }, due: null, evidence: [] })] };
    vi.spyOn(api, "readMeeting").mockResolvedValue(ok(notes) as never);
    const keep = vi.spyOn(api, "keepMeeting").mockResolvedValueOnce(fail("", {}) as never).mockResolvedValueOnce(fail("full", {}) as never).mockResolvedValue(ok({}) as never);
    renderPage(<MeetingsPanel />, { language: "en" });
    fireEvent.click(await screen.findByRole("button", { name: /^Weekly/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Show the evidence at 1:01" }));
    expect(screen.getByText(/I will send it\./).closest("li")!.getAttribute("aria-current")).toBe("true");
    const boxes = () => screen.getAllByRole("checkbox").slice(1);
    fireEvent.click(boxes()[1]!);
    fireEvent.click(boxes()[2]!);
    fireEvent.click(boxes()[2]!);
    const save = () => fireEvent.click(screen.getByRole("button", { name: "Save to the graph" }));
    save();
    expect(await screen.findByText("The meeting could not be saved to the graph.")).toBeTruthy();
    save();
    expect(await screen.findByText("full")).toBeTruthy();
    save();
    expect(await screen.findByText("Saved.")).toBeTruthy();
    expect(keep).toHaveBeenLastCalledWith("m1", ["a1", "a3"]);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByText("Saved.")).toBeNull();
  });

  it("shows empty and missing notes, and removes a meeting", async () => {
    listed(meeting({ in_graph: true }), meeting({ id: "m2", title: "Gone" }));
    vi.spyOn(api, "readMeeting").mockImplementation(async (id) => (id === "m1" ? ok({ meeting: meeting(), segments: [], actions: [] }) : fail("not here", null)) as never);
    const remove = vi.spyOn(api, "removeMeeting").mockResolvedValue(ok({}) as never);
    renderPage(<MeetingsPanel />, { language: "en" });
    fireEvent.click(await screen.findByRole("button", { name: /^Weekly/ }));
    expect(await screen.findByText("No action items were found.")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Save to the graph again" }).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: /^Gone/ }));
    expect(await screen.findByText("not here")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Remove Gone" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("m2"));
  });

  it("names who took something on", () => {
    expect([action(), action({ owner: null }), action({ owner: { kind: "person", name: "Kim" } })].map((item) => ownerName(item, "en"))).toEqual(["Speaker", "Owner unknown", "Kim"]);
  });
});
