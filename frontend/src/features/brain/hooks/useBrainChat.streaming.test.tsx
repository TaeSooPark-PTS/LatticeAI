import { act, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { latticeApi } from "@/api/client";
import { abortError, fakeChatStream, type FakeChatFrame } from "@/test/fakeChatStream";
import { setup } from "@/test/brainChatHarness";
import { useAppStore } from "@/store/appStore";
import { useConversationSession } from "../conversationSession";


beforeEach(() => {
  useConversationSession.getState().resetConversation();
  useConversationSession.setState({ draft: "", imageData: null });
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("useBrainChat streaming", () => {
  it("builds the answer on screen as frames arrive, not only at the end", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "chunk", text: "로컬에서 " },
        { kind: "chunk", text: "동작합니다." },
      ],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send: Promise<void>;
    await act(async () => {
      send = result.current.sendText("어디서 도나요?");
      await stream.started;
    });

    expect(result.current.streaming).toBe(true);
    expect(result.current.messages.at(-1)?.content).toBe("로컬에서 ");

    await act(async () => {
      stream.resume();
      await send;
    });

    expect(result.current.messages.at(-1)?.content).toBe("로컬에서 동작합니다.");
    expect(result.current.streaming).toBe(false);
    expect(stream.calls[0]!.message).toBe("어디서 도나요?");
  });

  it("attaches hybrid context as it arrives and marks the reply as a cloud answer", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "hybridContext", frame: { type: "hybrid_context", node_ids: ["n1", "n2"], keywords: ["릴리스"] } },
        { kind: "chunk", text: "부분" },
        {
          kind: "hybridDone",
          frame: {
            type: "hybrid_done",
            answer: "클라우드에서 답합니다.",
            provider: "Antigravity",
            model: "gemini-3.7-flash",
            sent_node_ids: ["n1", "n2"],
            kg_expansion: { status: "staged", plan: { provenance: { candidate_count: 2 } } },
          },
        },
      ],
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("릴리스 어떻게 하지");
    });

    const reply = result.current.messages.at(-1);
    expect(reply?.content).toBe("클라우드에서 답합니다.");
    expect(reply?.hybridContext?.nodeIds).toEqual(["n1", "n2"]);
    expect(reply?.cloudAnswer).toMatchObject({
      provider: "Antigravity",
      model: "gemini-3.7-flash",
      sentNodeCount: 2,
      expansion: { candidateCount: 2, stagedForReview: true },
    });
  });

  it("ignores unparseable hybrid frames and a hybrid update that no longer has an assistant reply", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "hybridContext", frame: { type: "hybrid_done" } },
        { kind: "hybridDone", frame: { type: "hybrid_context" } },
        { kind: "hybridContext", frame: { type: "hybrid_context", node_ids: ["late"] } },
        { kind: "hybridDone", frame: { type: "hybrid_done", answer: "늦음", model: "x" } },
      ],
      pauseAfter: 2,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send: Promise<void>;
    await act(async () => {
      send = result.current.sendText("하이브리드");
      await stream.started;
    });
    act(() => {
      useConversationSession.getState().setMessages([{ role: "user", content: "하이브리드" }]);
    });
    await act(async () => {
      stream.resume();
      await send;
    });

    expect(result.current.messages.at(-1)?.role).toBe("user");
    expect(result.current.messages.at(-1)?.cloudAnswer).toBeUndefined();
  });

  it("applies hybrid trailers when the live handlers never saw the frames", async () => {
    const stream = fakeChatStream({
      frames: [{ kind: "chunk", text: "미리" }],
      result: {
        hybridContext: { type: "hybrid_context", node_ids: ["n9"] },
        hybridDone: { type: "hybrid_done", answer: "최종", model: "m", sent_node_ids: [] },
      },
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("트레일러");
    });

    const reply = result.current.messages.at(-1);
    expect(reply?.content).toBe("최종");
    expect(reply?.hybridContext?.nodeIds).toEqual(["n9"]);
    expect(reply?.cloudAnswer?.sentNodeCount).toBe(1);
    expect(reply?.cloudAnswer?.model).toBe("m");
  });

  it("does not overwrite a live cloud answer with an empty trailer", async () => {
    const stream = fakeChatStream({
      frames: [{
        kind: "hybridDone",
        frame: { type: "hybrid_done", answer: "살아 있는 답", model: "live" },
      }],
      result: { hybridDone: { type: "hybrid_done", answer: "덮지 마", model: "trailer" } },
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("이미 표시됨");
    });

    expect(result.current.messages.at(-1)?.content).toBe("살아 있는 답");
    expect(result.current.messages.at(-1)?.cloudAnswer?.model).toBe("live");
  });

  it("keeps streamed text when hybrid_done has no answer, counting in-flight nodes", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "hybridContext", frame: { type: "hybrid_context", node_ids: ["a", "b"] } },
        { kind: "chunk", text: "토큰" },
        { kind: "hybridDone", frame: { type: "hybrid_done", answer: "", model: "m" } },
      ],
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("빈 답");
    });

    const reply = result.current.messages.at(-1);
    expect(reply?.content).toBe("토큰");
    expect(reply?.cloudAnswer?.sentNodeCount).toBe(2);
    expect(reply?.cloudAnswer?.model).toBe("m");
  });

  it("uses in-flight node ids when a trailer hybrid_done has none", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "hybridContext", frame: { type: "hybrid_context", node_ids: ["a", "b"] } },
        { kind: "chunk", text: "미리" },
      ],
      result: {
        hybridDone: { type: "hybrid_done", answer: "최종", model: "m", sent_node_ids: [] },
      },
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("컨텍스트만");
    });

    expect(result.current.messages.at(-1)?.content).toBe("최종");
    expect(result.current.messages.at(-1)?.cloudAnswer?.sentNodeCount).toBe(2);
  });

  it("counts trailer context nodes when the live reply has none yet", async () => {
    const stream = fakeChatStream({
      frames: [{ kind: "chunk", text: "미리" }],
      result: {
        hybridDone: { type: "hybrid_done", answer: "", model: "m", sent_node_ids: [] },
      },
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("노드 없음");
    });

    expect(result.current.messages.at(-1)?.content).toBe("미리");
    expect(result.current.messages.at(-1)?.cloudAnswer?.sentNodeCount).toBe(0);
  });

  it("sends network_mode only when this conversation is pinned to local", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "로컬" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("기본");
    });
    expect(stream.calls[0]!.network_mode).toBeUndefined();

    act(() => {
      useConversationSession.getState().setPreferLocalOnly(true);
    });
    await act(async () => {
      await result.current.sendText("로컬만");
    });
    expect(stream.calls[1]!.network_mode).toBe("local_only");
  });

  it("says when a message was spoken", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "네" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);
    const { result } = setup();
    await act(async () => result.current.sendText("안녕", true));
    await act(async () => result.current.sendText("안녕"));
    expect(stream.calls.map((call) => call.source)).toEqual(["voice", undefined]);
  });

  it("leaves the organism at rest once the answer is done, even after a recall pulse", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "trace", trace: { retrieved: 3 } },
        { kind: "chunk", text: "답변" },
      ],
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result, brainStates } = setup();
    await act(async () => {
      await result.current.sendText("기억에서 찾아줘");
    });
    expect(brainStates.some((call) => call.state === "recalling")).toBe(true);

    const settled = brainStates.length;
    await act(async () => {
      vi.advanceTimersByTime(2000);
    });

    const afterTimers = brainStates.slice(settled).map((call) => call.state);
    expect(afterTimers).not.toContain("thinking");
  });

  it("keeps a stopped answer honest instead of leaving an empty bubble", async () => {
    const stream = fakeChatStream({ frames: [], error: abortError() });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result, options } = setup();
    await act(async () => {
      await result.current.sendText("긴 질문");
    });

    expect(result.current.messages.at(-1)?.content).toContain("중단");
    expect(options.failIngestion).toHaveBeenCalledWith("chat", "stopped");
    expect(result.current.streaming).toBe(false);
  });

  it("stopStreaming aborts the run in flight", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "chunk", text: "생각 중" },
        { kind: "chunk", text: " 계속" },
      ],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send: Promise<void>;
    await act(async () => {
      send = result.current.sendText("멈춰볼 질문");
      await stream.started;
    });

    await act(async () => {
      result.current.stopStreaming();
      stream.resume();
      await send;
    });

    expect(result.current.messages.at(-1)?.content).toBe("생각 중");
    expect(result.current.streaming).toBe(false);
  });

  it("reports a refusal as an unavailable answer, not as a saved memory", async () => {
    const stream = fakeChatStream({ result: { error: "model not loaded" } });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result, options } = setup();
    await act(async () => {
      await result.current.sendText("질문");
    });

    expect(result.current.messages.at(-1)?.content).toContain("model not loaded");
    expect(options.failIngestion).toHaveBeenCalledWith("chat", "model not loaded");
    expect(options.completeIngestion).not.toHaveBeenCalled();
  });

  it("badges the answer with grounding and context quality from the trailer", async () => {
    const stream = fakeChatStream({
      frames: [{ kind: "chunk", text: "근거 있는 답" }],
      result: {
        grounding: { grounding: { status: "supported", reason: "notes.md" } },
        contextQuality: { context_quality: { mode: "graph", nodes: 3, limited: false } },
      },
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("근거는?");
    });

    const answer = result.current.messages.at(-1);
    expect(answer?.grounding).toBeTruthy();
    expect(answer?.contextQuality).toBeTruthy();
  });

  it("accumulates live agent_step frames on the reply as they stream", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "agentStep", step: { phase: "EXECUTING", event: "tool", action: "search", step: 1, ok: true } },
        { kind: "agentStep", step: { phase: "EXECUTING", event: "tool", action: "read_file", step: 2, ok: true } },
        { kind: "chunk", text: "정리했습니다." },
      ],
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("파일 정리해줘");
    });

    expect(result.current.messages.at(-1)?.agentSteps?.length).toBe(2);
  });

  it("answers without a model by saying so, and never opens a stream", async () => {
    const streamSpy = vi.spyOn(latticeApi, "streamChat");
    const { result, options } = setup({ modelReady: false });

    await act(async () => {
      await result.current.sendText("모델 없이 질문");
    });

    expect(streamSpy).not.toHaveBeenCalled();
    expect(result.current.messages.at(-1)?.content).toContain("모델");
    expect(options.beginIngestion).not.toHaveBeenCalled();
  });

  it("refuses to start a second run while one is streaming", async () => {
    const stream = fakeChatStream({
      frames: [{ kind: "chunk", text: "첫 답" }],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send: Promise<void>;
    await act(async () => {
      send = result.current.sendText("첫 질문");
      await stream.started;
    });

    await act(async () => {
      await result.current.sendText("끼어든 질문");
    });
    expect(stream.calls.length).toBe(1);

    await act(async () => {
      stream.resume();
      await send;
    });
  });

  it("regenerate drops the previous exchange and re-asks the same question", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "첫 답" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("같은 질문");
    });
    await waitFor(() => expect(result.current.messages.length).toBe(2));

    await act(async () => {
      await result.current.regenerate();
    });

    expect(stream.calls.length).toBe(2);
    expect(stream.calls[1]!.message).toBe("같은 질문");
    expect(result.current.messages.length).toBe(2);
  });

  it("keeps every send in one conversation so the thread survives", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "답" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.sendText("하나");
    });
    await act(async () => {
      await result.current.sendText("둘");
    });

    expect(stream.calls[0]!.conversation_id).toBeTruthy();
    expect(stream.calls[1]!.conversation_id).toBe(stream.calls[0]!.conversation_id);
  });
});

describe("useBrainChat presence and drafts", () => {
  it("listens while a real question is being typed, and rests otherwise", async () => {
    const { result, brainStates } = setup();
    act(() => {
      result.current.setDraft("여섯 글자 넘는 질문입니다");
    });
    await waitFor(() => expect(brainStates.at(-1)?.state).toBe("listening"));

    act(() => {
      result.current.setDraft("짧다");
    });
    await waitFor(() => expect(brainStates.at(-1)?.state).toBe("idle"));
  });

  it("send() posts the trimmed draft once and clears it", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "답" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.send();
    });
    expect(stream.calls.length).toBe(0);

    act(() => {
      result.current.setDraft("  보낼 질문  ");
    });
    await act(async () => {
      await result.current.send();
    });
    expect(stream.calls[0]!.message).toBe("보낼 질문");
    expect(result.current.draft).toBe("");
  });

  it("send() while an answer is streaming is refused", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "첫" }], pauseAfter: 1 });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send!: Promise<void>;
    await act(async () => {
      send = result.current.sendText("첫 질문");
      await stream.started;
    });

    act(() => {
      result.current.setDraft("끼어들 질문");
    });
    await act(async () => {
      await result.current.send();
    });
    expect(stream.calls.length).toBe(1);

    await act(async () => {
      stream.resume();
      await send;
    });
  });

  it("attaches the pending image to exactly one send, then clears it", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "그림이네요" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    act(() => {
      result.current.setImageData("data:image/png;base64,QUJD");
    });
    await act(async () => {
      await result.current.sendText("이 그림 뭐야?");
    });

    expect(stream.calls[0]!.image_data).toBe("data:image/png;base64,QUJD");
    expect(result.current.imageData).toBeNull();
  });
});

describe("useBrainChat regenerate edges", () => {
  it("does nothing while streaming or without a user turn", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "답" }], pauseAfter: 1 });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    await act(async () => {
      await result.current.regenerate();
    });
    expect(stream.calls.length).toBe(0);

    let send!: Promise<void>;
    await act(async () => {
      send = result.current.sendText("질문");
      await stream.started;
    });
    await act(async () => {
      await result.current.regenerate();
    });
    expect(stream.calls.length).toBe(1);

    await act(async () => {
      stream.resume();
      await send;
    });
  });

  it("trims exactly the last exchange whatever shape the tail has", async () => {
    const stream = fakeChatStream({ frames: [{ kind: "chunk", text: "다시" }] });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);
    const { result } = setup();

    act(() => {
      useConversationSession.getState().setMessages([{ role: "user", content: "질문" }]);
    });
    await act(async () => {
      await result.current.regenerate();
    });
    expect(stream.calls[0]!.message).toBe("질문");

    act(() => {
      useConversationSession.getState().setMessages([
        { role: "user", content: "질문2" },
        { role: "assistant", content: "답1" },
        { role: "assistant", content: "답2" },
      ]);
    });
    await act(async () => {
      await result.current.regenerate();
    });
    expect(stream.calls[1]!.message).toBe("질문2");
  });

  it("ignores trailing agent_step, approval, and agent frames if the conversation was cleared mid-stream", async () => {
    const stream = fakeChatStream({
      frames: [
        { kind: "chunk", text: "진행 중" },
        {
          kind: "agentStep",
          step: { phase: "tool", event: "tool_done", detail: "read_file" },
        },
        {
          kind: "agent",
          agent: {
            status: "awaiting_approval",
            run_id: "run-cleared",
            approval: {
              token: "tok-cleared",
              plan_summary: "plan",
            },
          },
        },
        {
          kind: "agent",
          agent: {
            final_state: "NEEDS_REVIEW",
            steps: [{ tool: "read_file", ok: true }],
          },
        },
      ],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);

    const { result } = setup();
    let send: Promise<void>;
    await act(async () => {
      send = result.current.sendText("작업 실행");
      await stream.started;
    });

    act(() => {
      useConversationSession.getState().setMessages([]);
    });

    await act(async () => {
      stream.resume();
      await send;
    });

    expect(result.current.messages).toEqual([]);
  });

  it("cancels pending rAF chunk on unmount and skips commit when session cleared mid-burst", async () => {
    const stream1 = fakeChatStream({
      frames: [{ kind: "chunk", text: "first " }],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream1.streamChat as never);

    const view1 = setup();
    let send1: Promise<void>;
    await act(async () => {
      send1 = view1.result.current.sendText("burst1");
      await stream1.started;
    });
    view1.unmount();
    await act(async () => {
      stream1.resume();
      await send1;
    });

    const stream2 = fakeChatStream({
      frames: [
        { kind: "chunk", text: "first " },
        { kind: "chunk", text: "second" },
      ],
      pauseAfter: 1,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream2.streamChat as never);
    const view2 = setup();
    let send2: Promise<void>;
    await act(async () => {
      send2 = view2.result.current.sendText("burst2");
      await stream2.started;
    });
    act(() => {
      useConversationSession.getState().setMessages([]);
    });
    await act(async () => {
      stream2.resume();
      await send2;
    });
    expect(useConversationSession.getState().messages).toEqual([]);
  });
});

describe("useBrainChat retrieval firing", () => {
  beforeEach(() => {
    useAppStore.setState({ activeFiringTrace: null });
  });

  async function ask(frames: FakeChatFrame[]) {
    const stream = fakeChatStream({ frames });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);
    const view = setup();
    await act(async () => {
      await view.result.current.sendText("질문");
    });
    return view;
  }

  it("publishes the nodes a trace frame or hybrid context matched", async () => {
    await ask([{ kind: "trace", trace: { graph_nodes: ["a"], graph_edges: [{ from: "a", to: "b" }] } }]);
    expect(useAppStore.getState().activeFiringTrace).toMatchObject({ nodeIds: ["a", "b"] });

    await ask([{ kind: "hybridContext", frame: { type: "hybrid_context", node_ids: ["h1"], matched_nodes: ["h1"] } }]);
    expect(useAppStore.getState().activeFiringTrace).toMatchObject({ nodeIds: ["h1"] });

    const { result } = await ask([{ kind: "hybridContext", frame: { type: "hybrid_context", keywords: ["k"] } }]);
    expect(result.current.messages.at(-1)?.hybridContext?.keywords).toEqual(["k"]);
    expect(useAppStore.getState().activeFiringTrace).toBeNull();
  });

  it("does not leave the previous question's nodes firing under an answer that matched nothing", async () => {
    useAppStore.setState({ activeFiringTrace: { nodeIds: ["stale"], edges: [], timestamp: 1 } });
    await ask([{ kind: "trace", trace: { mode: "none" } }, { kind: "chunk", text: "답" }]);
    expect(useAppStore.getState().activeFiringTrace).toBeNull();
  });

  it("runs opt-in web fallback in session scope and attaches web_search_offer and web_results", async () => {
    const stream = fakeChatStream({
      frames: [{ kind: "chunk", text: "웹 검색 결과" }],
      result: {
        webSearchOffer: {
          suggested: true,
          query: "masked query",
          reason: "no_retrieved_evidence",
          policy_locked: false,
        },
        webResults: [
          {
            source: "web",
            citation_id: "web:1",
            title: "Web Title",
            url: "https://example.com",
            snippet: "Snippet",
          },
        ],
      } as never,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(stream.streamChat as never);
    const { result } = setup({ modelReady: false });

    await act(async () => {
      await result.current.runWebFallback("   ");
    });
    expect(stream.calls).toHaveLength(0);

    await act(async () => {
      await result.current.runWebFallback("masked query");
    });
    expect(stream.calls[0]).toMatchObject({
      message: "masked query",
      allow_web_fallback: true,
      web_search_query: "masked query",
    });
    expect(result.current.messages.at(-1)?.webSearchOffer?.query).toBe("masked query");
    expect(result.current.messages.at(-1)?.webResults?.[0]?.source).toBe("web");

    const fallbackFromGrounding = fakeChatStream({
      frames: [{ kind: "chunk", text: "근거" }],
      result: {
        grounding: {
          status: "web_fallback",
          web_search_offer: { suggested: true, query: "from-grounding", reason: "no_retrieved_evidence" },
          web_results: [{ title: "G", url: "https://g.test", snippet: "S" }],
        },
      } as never,
    });
    vi.spyOn(latticeApi, "streamChat").mockImplementation(fallbackFromGrounding.streamChat as never);
    await act(async () => {
      await result.current.sendText("질문", false, { allowWebFallback: true });
    });
    expect(result.current.messages.at(-1)?.webSearchOffer?.query).toBe("from-grounding");
    expect(result.current.messages.at(-1)?.webResults?.[0]?.title).toBe("G");
  });
});
