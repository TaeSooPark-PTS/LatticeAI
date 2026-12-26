import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as speech from "@/api/speech";
import { latticeApi, type ReviewItem } from "@/api/client";
import { AgentApprovalCard } from "@/features/brain/AgentApprovalCard";
import { useConversationSession } from "@/features/brain/conversationSession";
import { ReviewInbox } from "@/features/review/ReviewInbox";
import { useAppStore } from "@/store/appStore";
import { allModels, FakeNode, FakeSocket, installFakeSound } from "@/test/fakeSound";
import { fail, ok, renderPage } from "@/test/renderPage";
import { commandIn, mayBeAnswer } from "./commands";
import { resetVoiceSession, useSharedVoice, useSpokenChat, useVoiceSession, useWaitingForVoice, type Settled } from "./session";
import VoiceHost from "./VoiceHost";

vi.mock("./sound.worklet.ts?worker&url", () => ({ default: "/worklet.js" }));

beforeEach(() => {
  installFakeSound();
  resetVoiceSession();
  window.location.hash = "/settings";
  useAppStore.setState({ language: "en", workspaceId: null, apiBase: "" } as never);
  vi.spyOn(speech, "listSpeechModels").mockResolvedValue(ok({ available: true, reason: null, models: allModels }) as never);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const at = () => window.location.hash.replace("#", "");
const hear = (text: string) => act(async () => {
  FakeSocket.last().tell({ event: "speech_started", audio_epoch: 1 });
  FakeSocket.last().tell({ event: "segment", text, command: { command: "say" } });
  await new Promise((resolve) => setTimeout(resolve, 5));
});
const spoken = () => FakeSocket.last().asked().filter((asked) => asked.type === "speak").map((asked) => asked.text);
const listening = () => waitFor(() => expect(useVoiceSession.getState().voice?.phase).toBe("on"));

describe("what a command is", () => {
  it.each([
    ["설정 열어 줘.", { do: "go", target: "/settings" }],
    ["기억 화면으로 이동해줘", { do: "go", target: "/memory" }],
    ["Open the knowledge graph, please", { do: "go", target: "/knowledge-graph" }],
    ["Go to settings.", { do: "go", target: "/settings" }],
    ["뒤로 가 줘", { do: "back" }],
    ["스크롤 내려 줘", { do: "down" }],
    ["scroll up", { do: "up" }],
    ["요약해 주세요", { do: "summarize" }],
    ["What's waiting?", { do: "waiting" }],
    ["승인할 거 있어요?", { do: "waiting" }],
    ["도움말", { do: "help" }],
    ["음성 꺼 줘", { do: "end" }],
    ["승인", { do: "approve", nth: null }],
    ["승인해 줘", { do: "approve", nth: null }],
    ["두 번째 거 승인해 주세요", { do: "approve", nth: 2 }],
    ["두 번째 건 승인해 주세요.", { do: "approve", nth: 2 }],
    ["3번 거절", { do: "decline", nth: 3 }],
    ["Approve the first one.", { do: "approve", nth: 1 }],
    ["reject number two", { do: "decline", nth: 2 }],
    ["기열 화면으로 이동해 줘.", { do: "go", target: "/memory" }],
    ["승인 알 거 있어요.", { do: "waiting" }],
    ["스크롤 내려 저", { do: "down" }],
    ["기어 보여 줘", { do: "go", target: "/memory" }],
    ["승인할 거 있어요. 요.", { do: "waiting" }],
    ["두 번째 거 승인해 줘. 세요.", { do: "approve", nth: 2 }],
    ["검토함 열었어.", { do: "go", target: "/review" }],
    ["뒤로 갔어", { do: "back" }],
  ])("%s", (text, command) => expect(commandIn(text)).toEqual(command));

  it.each(["응", "yes", "네 그렇게 해 줘", "승인 절차를 설명해 줘", "설정을 어떻게 바꿔?", "I approve of that plan in general", "요약하지 마", "!", "순인해 줘", "두 번째 거 수민해 줘", "새 파일 열어 줘", "창문 열어 줘", "고맙습니다", "기옥 보여 줘"])(
    "leaves %s to the chat", (text) => expect(commandIn(text)).toBeNull(),
  );
});

describe("what may have been an approval", () => {
  it.each(["순인해 줘", "수민해 줘.", "두 번째 거 수민해 줘", "성인", "거저래 줘", "거절해 저", "approved", "declined it"])("asks again after %s", (text) => {
    expect(commandIn(text)).toBeNull();
    expect(mayBeAnswer(text)).toBe(true);
  });

  it.each(["승인 절차를 설명해 줘", "고맙습니다", "응", "yes", "오늘 날씨 알려 줘", "거실 불 켜 줘", "요약하지 마", "prove it to me", "!"])("lets %s through", (text) => {
    expect(mayBeAnswer(text)).toBe(false);
  });
});

function Chat({ send, streaming = false, answer = null, ready = true }: { send: (text: string) => void; streaming?: boolean; answer?: string | null; ready?: boolean }) {
  useSpokenChat({ ready, streaming, answer, conversationId: "c1", send, interrupt: vi.fn() });
  return null;
}
function Item({ id, settle }: { id: string; settle: (approve: boolean) => Promise<Settled> }) {
  useWaitingForVoice(id, `Item ${id}`, true, settle);
  return null;
}

describe("moving by voice", () => {
  it("goes to a page, back and through it, and keeps talking", async () => {
    const back = vi.spyOn(window.history, "back").mockImplementation(() => undefined);
    const scrollBy = vi.fn();
    const box = document.createElement("div");
    Object.assign(box, { scrollBy });
    Object.defineProperties(box, { scrollHeight: { value: 900 }, clientHeight: { value: 100 } });
    box.style.overflowY = "auto";
    document.body.append(box);
    document.elementFromPoint = () => box;
    render(<VoiceHost language="en" />);
    await listening();
    await hear("Open memory");
    expect(at()).toBe("/memory");
    await hear("go back");
    expect(back).toHaveBeenCalled();
    await hear("scroll down");
    await hear("scroll up");
    expect(scrollBy.mock.calls.map(([to]) => Math.sign(to.top))).toEqual([1, -1]);
    await hear("help");
    expect(screen.getByRole("region", { name: "Voice captions" }).textContent).toContain("You can say");
    expect(spoken()).toHaveLength(1);
    expect(FakeSocket.all).toHaveLength(1);
    await hear("stop listening");
    expect(FakeSocket.last().closed).toBe(true);
    Reflect.deleteProperty(document, "elementFromPoint");
    box.remove();
  });

  it("takes other words to the chat once it can answer", async () => {
    render(<VoiceHost language="en" />);
    await listening();
    await hear("What did I plan for today");
    expect(at()).toBe("/brain");
    const send = vi.fn();
    const page = render(<Chat send={send} ready={false} />);
    expect(send).not.toHaveBeenCalled();
    page.rerender(<Chat send={send} />);
    expect(send).toHaveBeenCalledExactlyOnceWith("What did I plan for today");
    page.rerender(<Chat send={send} streaming answer="Two" />);
    page.rerender(<Chat send={send} answer="Two meetings." />);
    expect(spoken()).toEqual(["Two meetings."]);
    await hear("summarize");
    expect(send).toHaveBeenLastCalledWith("Summarize our conversation so far in a few sentences.");
    page.unmount();
    await hear("summarize");
    expect(useVoiceSession.getState().said).toBe("Summarize what I saved recently in a few sentences.");
  });

  it("captions what is heard and read, then lets it fade", async () => {
    render(<VoiceHost language="en" />);
    await listening();
    act(() => {
      FakeSocket.last().tell({ event: "speech_started", audio_epoch: 1 });
      FakeSocket.last().tell({ event: "partial", stable: "Good ", tentative: "mor" });
    });
    const captions = () => screen.getByRole("region", { name: "Voice captions" });
    expect(captions().querySelector("[data-tentative]")?.textContent).toBe("mor");
    expect(captions().textContent).toContain("Good mor");
    vi.useFakeTimers();
    act(() => FakeSocket.last().tell({ event: "speech_ended" }));
    act(() => vi.advanceTimersByTime(6_100));
    expect(captions().textContent).not.toContain("Good");
    vi.useRealTimers();
    act(() => useVoiceSession.getState().voice!.tell("Read aloud."));
    act(() => FakeNode.last("lattice-speaker").port.onmessage?.({ data: true }));
    expect(captions().textContent).toContain("Read aloud.");
  });
});

describe("approving by voice", () => {
  it("settles the one that was named and says so", async () => {
    const first = vi.fn(async () => "done" as const);
    const second = vi.fn(async () => "press" as const);
    render(<><VoiceHost language="en" /><Item id="1" settle={first} /><Item id="2" settle={second} /></>);
    await listening();
    await hear("yes");
    await hear("approve");
    expect(first).not.toHaveBeenCalled();
    expect(spoken().pop()).toContain("Say which one");
    await hear("decline the first one");
    expect(first).toHaveBeenCalledWith(false);
    expect(spoken().pop()).toBe("Declined: Item 1");
    await hear("approve the second");
    expect(spoken().pop()).toContain("cannot be approved by voice");
    await hear("approve the fifth");
    expect(spoken().pop()).toContain("Waiting for approval: 2.");
    second.mockRejectedValueOnce(new Error("lost") as never);
    await hear("approve the second");
    expect(spoken().pop()).toBe("That did not work: Item 2");
  });

  it("asks again when an approval was not heard clearly, and approves nothing", async () => {
    const settle = vi.fn(async () => "done" as const);
    const send = vi.fn();
    const waiting = render(<><VoiceHost language="ko" /><Chat send={send} /><Item id="1" settle={settle} /></>);
    await listening();
    await hear("순인해 줘");
    expect(spoken().pop()).toContain("다시 말씀하세요");
    expect(settle).not.toHaveBeenCalled();
    expect(send).not.toHaveBeenCalled();
    await hear("승인해 줘");
    expect(settle).toHaveBeenCalledWith(true);
    waiting.rerender(<><VoiceHost language="ko" /><Chat send={send} /></>);
    await hear("순인해 줘");
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("lists what waits when it is asked", async () => {
    render(<><VoiceHost language="en" /><Item id="1" settle={vi.fn()} /></>);
    await listening();
    await hear("what is waiting");
    expect(spoken().pop()).toContain("1. Item 1");
  });

  it("says when an approval or a review did not work", async () => {
    vi.spyOn(latticeApi, "resumeAgentApproval").mockResolvedValue(fail("down", {}, 500) as never);
    const card = render(<><VoiceHost language="en" /><AgentApprovalCard language="en" onResolved={vi.fn()} approval={{ runId: "r1", token: "t1", expiresAt: "", planSummary: "Write the note", plan: null, status: "pending" }} /></>);
    await listening();
    await hear("approve");
    expect(spoken().pop()).toBe("That did not work: Write the note");
    card.unmount();
    const item = { id: "i1", title: "Every morning", source: "workflow_run", kind: "automation_draft", status: "pending", effective_status: "pending", payload: {}, provenance: {}, summary: "" } as unknown as ReviewItem;
    renderPage(<><VoiceHost language="en" /><ReviewInbox /></>, { language: "en", api: { automationReviews: ok({ items: [item] }), approveReviewItem: async () => fail("down", item) } });
    await listening();
    await waitFor(() => expect(useVoiceSession.getState().waiting).toHaveLength(1));
    await hear("approve");
    expect(spoken().pop()).toBe("That did not work: Every morning");
  });

  it("does nothing by voice while no voice is on", () => {
    resetVoiceSession();
    const { result } = renderHook(() => useSharedVoice());
    for (const work of ["end", "goOn", "hush"] as const) result.current[work]();
    result.current.hold(true);
    result.current.tell("unheard");
    expect(useVoiceSession.getState()).toMatchObject({ wanted: false, voice: null });
  });

  it("opens the place where approvals wait", async () => {
    render(<VoiceHost language="en" />);
    await listening();
    await hear("what is waiting");
    expect(at()).toBe("/review");
    useConversationSession.setState({ messages: [{ role: "assistant", content: "", approval: { runId: "r", token: "t", expiresAt: "", planSummary: "", plan: null, status: "pending" } }] });
    await hear("approve");
    expect(at()).toBe("/brain");
    useConversationSession.setState({ messages: [] });
  });

  it("asks for a press when a run needs one", async () => {
    const resume = vi.spyOn(latticeApi, "resumeAgentApproval").mockResolvedValueOnce(fail("no", { detail: { error: "needs_press" } }, 409) as never).mockResolvedValueOnce(ok({ status: "ok" }) as never);
    const onResolved = vi.fn();
    render(<><VoiceHost language="en" /><AgentApprovalCard language="en" onResolved={onResolved} approval={{ runId: "r1", token: "t1", expiresAt: "", planSummary: "Write the note\nmore", plan: null, status: "pending" }} /></>);
    await listening();
    await hear("approve");
    expect(resume).toHaveBeenCalledWith({ run_id: "r1", approval_token: "t1", approve: true, by_voice: true });
    expect(onResolved).not.toHaveBeenCalled();
    expect(spoken().pop()).toContain("Write the note");
    await hear("approve");
    expect(onResolved).toHaveBeenCalledWith({ kind: "finished", payload: { status: "ok" } });
    expect(spoken().pop()).toBe("Approved: Write the note");
    fireEvent.click(screen.getByTestId("approval-approve"));
    await waitFor(() => expect(resume).toHaveBeenLastCalledWith({ run_id: "r1", approval_token: "t1", approve: true }));
  });

  it("asks for a press when a review needs one", async () => {
    const item = { id: "i1", title: "Every morning", source: "workflow_run", kind: "automation_draft", status: "pending", effective_status: "pending", payload: {}, provenance: {}, summary: "" } as unknown as ReviewItem;
    const approveReviewItem = vi.fn(async () => fail("needs_press", item, 409));
    const dismissReviewItem = vi.fn(async () => ok(item));
    renderPage(<><VoiceHost language="en" /><ReviewInbox /></>, { language: "en", api: { automationReviews: ok({ items: [item] }), approveReviewItem, dismissReviewItem } });
    await listening();
    await waitFor(() => expect(useVoiceSession.getState().waiting).toHaveLength(1));
    await hear("approve");
    expect(approveReviewItem).toHaveBeenCalledWith("i1", true);
    expect(spoken().pop()).toContain("cannot be approved by voice");
    await hear("decline");
    expect(dismissReviewItem).toHaveBeenCalledWith("i1");
    expect(spoken().pop()).toBe("Declined: Every morning");
  });
});
