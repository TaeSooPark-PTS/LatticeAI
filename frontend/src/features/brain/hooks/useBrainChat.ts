import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";

import { latticeApi } from "@/api/client";
import { triggerBrainRecall, type BrainState } from "@/components/LivingBrain";
import { extractFiringTrace } from "@/features/brain3d/brainGrowth";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { type ApprovalResolution, parseApprovalPayload } from "../approvalFlow";
import {
  agentPayloadFiles,
  parseAgentStepEvent,
  parseAgentTranscript,
  cloudAnswerFromDone,
  parseContextQuality,
  parseGrounding,
  parseHybridContext,
  parseHybridDone,
  parseLoopSummary,
  parseRunExplanation,
} from "../brainData";
import { useConversationSession } from "../conversationSession";
import { parseWebResults, parseWebSearchOffer } from "../WebFallbackCard";
import { useHold } from "@/lib/held";
import { useStickyBottom } from "./useStickyBottom";
import type {
  BrainProactiveAction,
  BrainProactiveActivity,
  IngestionSourceType,
  Message,
} from "../types";

export function useBrainChat({
  language,
  modelReady,
  onBrainChange,
  setMemoryFeedback,
  announceSaved,
  beginIngestion,
  completeIngestion,
  failIngestion,
  setLastRecallQuery,
  attachAnswerProof,
}: {
  language: Language;
  modelReady: boolean;
  onBrainChange: (state: BrainState, intensity?: number) => void;
  setMemoryFeedback: React.Dispatch<React.SetStateAction<string | null>>;
  announceSaved: (message: string) => void;
  beginIngestion: (sourceType: IngestionSourceType, label: string) => void;
  completeIngestion: (sourceType: IngestionSourceType, data?: unknown) => Promise<{ memories: number; entities: number }>;
  failIngestion: (sourceType: IngestionSourceType, reason: string) => void;
  setLastRecallQuery: React.Dispatch<React.SetStateAction<string>>;
  attachAnswerProof: (query: string) => Promise<boolean>;
}) {
  const qc = useQueryClient();
  const messages = useConversationSession((state) => state.messages);
  const setMessages = useConversationSession((state) => state.setMessages);
  const conversationId = useConversationSession((state) => state.conversationId);
  const setConversationId = useConversationSession((state) => state.setConversationId);
  const preferLocalOnly = useConversationSession((state) => state.preferLocalOnly);
  const setPreferLocalOnly = useConversationSession((state) => state.setPreferLocalOnly);
  const setWebFallbackSession = useConversationSession((state) => state.setWebFallbackSession);
  const draft = useConversationSession((state) => state.draft);
  const setDraft = useConversationSession((state) => state.setDraft);
  const imageData = useConversationSession((state) => state.imageData);
  const setImageData = useConversationSession((state) => state.setImageData);
  const [streaming, setStreaming] = React.useState(false);
  const [proactiveActivities, setProactiveActivities] = React.useState<BrainProactiveActivity[]>([]);
  useHold(streaming);
  const streamRef = useStickyBottom<HTMLDivElement>(messages);
  const abortRef = React.useRef<AbortController | null>(null);
  const recallTimerRef = React.useRef<number | null>(null);
  const rafChunkRef = React.useRef<number | null>(null);
  const pendingTextRef = React.useRef<string | null>(null);

  const delegateMutation = useMutation({
    mutationFn: async (goal: string) => {
      const result = await latticeApi.runAgent(goal, ["planner", "executor", "reviewer"]);
      if (!result.ok) throw new Error(result.error || t(language, "ui.status.unavailable"));
      return result;
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["memoryManager"] });
      void qc.invalidateQueries({ queryKey: ["memoryBrainBrief"] });
      void qc.invalidateQueries({ queryKey: ["graphPreview"] });
      void qc.invalidateQueries({ queryKey: ["graph"] });
      void qc.invalidateQueries({ queryKey: ["agentRuntime"] });
      setMemoryFeedback(t(language, "brain.delegate.done"));
      window.setTimeout(() => setMemoryFeedback(null), 4200);
    },
    onError: (error) => setMemoryFeedback(t(language, "brain.delegate.failed", { reason: String(error) })),
  });

  React.useEffect(() => {
    if (streaming) onBrainChange("thinking", 0.94);
    else if (draft.trim().length > 4) onBrainChange("listening", 0.76);
    else onBrainChange("idle", 0.58);
  }, [draft, onBrainChange, streaming]);

  React.useEffect(() => () => {
    if (recallTimerRef.current !== null) window.clearTimeout(recallTimerRef.current);
    if (rafChunkRef.current !== null) window.cancelAnimationFrame(rafChunkRef.current);
    abortRef.current?.abort();
  }, []);

  async function send() {
    const text = draft.trim();
    if (!text || streaming) return;
    setDraft("");
    await sendText(text);
  }

  async function regenerate() {
    if (streaming) return;
    const lastUser = [...messages].reverse().find((message) => message.role === "user");
    if (!lastUser) return;
    setMessages((items) => {
      const next = [...items];
      if (next[next.length - 1]?.role === "assistant") next.pop();
      if (next[next.length - 1]?.role === "user") next.pop();
      return next;
    });
    await sendText(lastUser.content);
  }

  async function runWebFallback(query: string) {
    const trimmed = query.trim();
    if (!trimmed || streaming) return;
    setWebFallbackSession(true);
    setPreferLocalOnly(false);
    await sendText(trimmed, false, { allowWebFallback: true, webSearchQuery: trimmed });
  }

  async function sendText(
    text: string,
    spoken = false,
    webOpts?: { allowWebFallback?: boolean; webSearchQuery?: string },
  ) {
    if (!text || streaming) return;
    const activeConversationId = conversationId || `brain-${Date.now()}`;
    if (!conversationId) setConversationId(activeConversationId);
    if (!modelReady && !webOpts?.allowWebFallback) {
      setMessages((items) => [
        ...items,
        { role: "user", content: text },
        { role: "assistant", content: t(language, "brain.noModel.message") },
      ]);
      setImageData(null);
      setMemoryFeedback(t(language, "brain.noModel.status"));
      return;
    }

    setMessages((items) => [...items, { role: "user", content: text }, { role: "assistant", content: "" }]);
    setImageData(null);
    setStreaming(true);
    useAppStore.getState().setActiveFiringTrace(null);
    setMemoryFeedback(null);
    beginIngestion("chat", text.slice(0, 120));
    onBrainChange("thinking", 0.96);
    const controller = new AbortController();
    abortRef.current = controller;
    const scope = useConversationSession.getState().scope.signal;
    const signal = AbortSignal.any([controller.signal, scope]);
    const commitStreamText = (content: string) => {
      setMessages((items) => {
        const next = [...items];
        const last = next[next.length - 1];
        if (!last || last.role !== "assistant") return items;
        next[next.length - 1] = { ...last, content };
        return next;
      });
    };
    const flushPendingChunk = () => {
      if (rafChunkRef.current !== null) {
        window.cancelAnimationFrame(rafChunkRef.current);
        rafChunkRef.current = null;
      }
      if (pendingTextRef.current !== null) {
        const pending = pendingTextRef.current;
        pendingTextRef.current = null;
        if (!scope.aborted) commitStreamText(pending);
      }
    };
    try {
      const snapshot = qc.getQueryData<{ data: { snapshot_id?: string } }>(["graph"])?.data?.snapshot_id;
      const result = await latticeApi.streamChat(
        {
          message: text,
          spatial_snapshot_id: snapshot,
          conversation_id: activeConversationId,
          image_data: imageData || undefined,
          ...(spoken ? { source: "voice" } : {}),
          ...(preferLocalOnly && !webOpts?.allowWebFallback ? { network_mode: "local_only" } : {}),
          ...(webOpts?.allowWebFallback
            ? { allow_web_fallback: true, web_search_query: webOpts.webSearchQuery || text }
            : {}),
        },
        {
          signal,
          onChunk: (_delta, fullText) => {
            if (rafChunkRef.current === null) {
              commitStreamText(fullText);
              rafChunkRef.current = window.requestAnimationFrame(flushPendingChunk);
            } else {
              pendingTextRef.current = fullText;
            }
          },
          onHybridContext: (frame) => {
            const hybridContext = parseHybridContext(frame);
            if (!hybridContext) return;
            const firing = extractFiringTrace(frame);
            if (firing) useAppStore.getState().setActiveFiringTrace(firing);
            setMessages((items) => {
              const next = [...items];
              const last = next[next.length - 1];
              if (last?.role !== "assistant") return items;
              next[next.length - 1] = { ...last, hybridContext };
              return next;
            });
          },
          onHybridDone: (frame) => {
            flushPendingChunk();
            const done = parseHybridDone(frame);
            if (!done) return;
            setMessages((items) => {
              const next = [...items];
              const last = next[next.length - 1];
              if (last?.role !== "assistant") return items;
              next[next.length - 1] = {
                ...last,
                content: done.answer || last.content,
                cloudAnswer: cloudAnswerFromDone(done, last.hybridContext?.nodeIds.length || 0),
              };
              return next;
            });
          },
          onAgentStep: (step) => {
            const parsed = parseAgentStepEvent(step);
            if (!parsed) return;
            setMessages((items) => {
              const next = [...items];
              const last = next[next.length - 1];
              if (last?.role !== "assistant") return items;
              next[next.length - 1] = {
                ...last,
                role: "assistant",
                agentSteps: [...(last.agentSteps || []), parsed],
              };
              return next;
            });
          },
          onAgent: (agent) => {
            const approval = parseApprovalPayload(agent);
            if (approval) {
              setMessages((items) => {
                const next = [...items];
                const last = next[next.length - 1];
                if (last?.role !== "assistant") return items;
                next[next.length - 1] = { ...last, approval };
                return next;
              });
              return;
            }
            const files = agentPayloadFiles(agent);
            const agentState =
              agent.final_state === "NEEDS_REVIEW" || agent.final_state === "FAILED"
                ? agent.final_state
                : undefined;
            const loopSummary = parseLoopSummary(agent.loop);
            const runExplanation = parseRunExplanation(agent.explanation, language);
            const transcriptSteps = parseAgentTranscript(agent.steps);
            if (
              !files.length && !agentState && !loopSummary
              && !runExplanation && !transcriptSteps.length
            ) return;
            setMessages((items) => {
              const next = [...items];
              const current = next[next.length - 1];
              if (current?.role !== "assistant") return items;
              const agentSteps = current.agentSteps?.length
                ? current.agentSteps
                : transcriptSteps;
              next[next.length - 1] = {
                ...current,
                ...(files.length ? { files } : {}),
                ...(agentState ? { agentState } : {}),
                ...(loopSummary ? { loopSummary } : {}),
                ...(runExplanation ? { runExplanation } : {}),
                ...(agentSteps.length ? { agentSteps } : {}),
              };
              return next;
            });
          },
          onTrace: (trace) => {
            if (!trace) return;
            const firing = extractFiringTrace(trace);
            if (firing) useAppStore.getState().setActiveFiringTrace(firing);
            onBrainChange("recalling", 0.9);
            triggerBrainRecall();
            if (recallTimerRef.current !== null) window.clearTimeout(recallTimerRef.current);
            recallTimerRef.current = window.setTimeout(() => onBrainChange("thinking", 0.9), 900);
          },
        },
      );
      flushPendingChunk();
      if (scope.aborted) return;
      if (result.error) {
        const notice = [t(language, "brain.unavailable"), result.error].join(" ");
        setMessages((items) => replaceTrailingAssistant(items, [result.text, notice].filter(Boolean).join("\n\n")));
        failIngestion("chat", String(result.error));
      } else {
        const contextQuality = parseContextQuality("contextQuality" in result ? result.contextQuality : null)
          || parseContextQuality(result.trace);
        const grounding = parseGrounding("grounding" in result ? result.grounding : null)
          || parseGrounding(result.trace);
        const hybridContext = parseHybridContext("hybridContext" in result ? result.hybridContext : null);
        const hybridDone = parseHybridDone("hybridDone" in result ? result.hybridDone : null);
        const webSearchOffer = parseWebSearchOffer("webSearchOffer" in result ? result.webSearchOffer : null)
          || parseWebSearchOffer("grounding" in result ? result.grounding : null);
        const webResults = parseWebResults("webResults" in result ? result.webResults : null);
        const resolvedWebResults = webResults.length
          ? webResults
          : parseWebResults("grounding" in result ? result.grounding : null);
        if (hybridDone) void qc.invalidateQueries({ queryKey: ["networkBoundary"] });
        if (contextQuality || grounding || hybridContext || hybridDone || webSearchOffer || resolvedWebResults.length) {
          setMessages((items) => {
            const next = [...items];
            for (let index = next.length - 1; index >= 0; index -= 1) {
              const current = next[index]!;
              if (current.role === "assistant") {
                next[index] = {
                  ...current,
                  ...(contextQuality ? { contextQuality } : {}),
                  ...(grounding ? { grounding } : {}),
                  ...(webSearchOffer ? { webSearchOffer } : {}),
                  ...(resolvedWebResults.length ? { webResults: resolvedWebResults } : {}),
                  ...(hybridContext && !current.hybridContext ? { hybridContext } : {}),
                  ...(hybridDone && !current.cloudAnswer
                    ? {
                      content: hybridDone.answer || current.content,
                      cloudAnswer: cloudAnswerFromDone(
                        hybridDone,
                        current.hybridContext?.nodeIds.length || hybridContext?.nodeIds.length || 0,
                      ),
                    }
                    : {}),
                };
                break;
              }
            }
            return next;
          });
        }
        setLastRecallQuery(text);
        const counts = await completeIngestion("chat");
        announceSaved(t(language, "brain.saved", { topics: counts.entities, memories: counts.memories }));
        triggerBrainRecall();
        void attachAnswerProof(text);
      }
    } catch (error) {
      flushPendingChunk();
      if (scope.aborted) return;
      const aborted = error instanceof DOMException && error.name === "AbortError";
      setMessages((items) => {
        const next = [...items];
        const last = next[next.length - 1];
        if (last?.role === "assistant" && !last.content.trim()) {
          next[next.length - 1] = {
            ...last,
            content: aborted
              ? t(language, "brain.stopped.empty")
              : `${t(language, "brain.unavailable")}: ${error instanceof Error ? error.message : String(error)}`,
          };
        }
        return next;
      });
      setMemoryFeedback(aborted ? t(language, "brain.stopped") : null);
      failIngestion("chat", aborted ? "stopped" : error instanceof Error ? error.message : String(error));
    } finally {
      if (recallTimerRef.current !== null) {
        window.clearTimeout(recallTimerRef.current);
        recallTimerRef.current = null;
      }
      if (abortRef.current === controller) abortRef.current = null;
      setStreaming(false);
      for (const key of ["chatHistory", "memoryManager", "graphPreview", "graph", "memoryBrainProof", "memoryBrainBrief"]) {
        void qc.invalidateQueries({ queryKey: [key] });
      }
    }
  }

  function handleApprovalResolved(messageIndex: number, resolution: ApprovalResolution) {
    setMessages((items) => {
      const message = items[messageIndex];
      if (!message?.approval || resolution.kind === "press") return items;
      const next = [...items];
      if (resolution.kind === "finished") {
        const agent = resolution.payload;
        const files = agentPayloadFiles(agent);
        const agentState =
          agent.final_state === "NEEDS_REVIEW" || agent.final_state === "FAILED"
            ? agent.final_state
            : undefined;
        const response = typeof agent.response === "string" ? agent.response.trim() : "";
        const loopSummary = parseLoopSummary(agent.loop);
        const runExplanation = parseRunExplanation(agent.explanation, language);
        const transcriptSteps = parseAgentTranscript(agent.steps);
        const agentSteps = message.agentSteps?.length ? message.agentSteps : transcriptSteps;
        next[messageIndex] = {
          ...message,
          content: response || message.content,
          ...(files.length ? { files } : {}),
          ...(agentState ? { agentState } : {}),
          ...(loopSummary ? { loopSummary } : {}),
          ...(runExplanation ? { runExplanation } : {}),
          ...(agentSteps.length ? { agentSteps } : {}),
          approval: { ...message.approval, status: "approved" },
        };
      } else if (resolution.kind === "error") {
        next[messageIndex] = {
          ...message,
          approval: { ...message.approval, status: "error", errorReason: resolution.reason },
        };
      } else {
        next[messageIndex] = {
          ...message,
          approval: {
            ...message.approval,
            status: resolution.kind,
            ...(resolution.kind === "expired" && resolution.replanMessage
              ? { replanMessage: resolution.replanMessage }
              : {}),
          },
        };
      }
      return next;
    });
    if (resolution.kind === "finished") {
      triggerBrainRecall();
      for (const key of ["chatHistory", "memoryManager", "graphPreview", "graph", "memoryBrainProof", "memoryBrainBrief", "agentRuntime"]) {
        void qc.invalidateQueries({ queryKey: [key] });
      }
    }
  }

  async function createActionItem(content: string): Promise<boolean> {
    const trimmed = content.trim();
    if (!trimmed) return false;
    const lastUser = [...messages].reverse().find((message) => message.role === "user");
    const title = (lastUser?.content || t(language, "brain.action.defaultTitle")).trim().slice(0, 96);
    const result = await latticeApi.createReviewItem({
      title,
      summary: trimmed.slice(0, 420),
      source: "chat_followup",
      kind: "task_draft",
      payload: { answer_preview: trimmed.slice(0, 2000), conversation_id: conversationId || "" },
      provenance: { conversation_id: conversationId || "", source_detail: "brain_chat" },
    });
    if (result.ok) announceSaved(t(language, "brain.action.saved"));
    else setMemoryFeedback(t(language, "brain.action.saveFailed", { reason: result.error || String(result.status || "") }));
    return result.ok;
  }

  function recordProactiveActivity(
    action: BrainProactiveAction,
    status: BrainProactiveActivity["status"],
    detail?: string,
    id = `${action.id}-${Date.now()}`,
  ) {
    const now = Date.now();
    setProactiveActivities((items) => {
      const existing = items.find((item) => item.id === id);
      return [{
        id,
        actionId: action.id,
        labelKey: action.labelKey,
        intent: action.intent,
        status,
        startedAt: existing?.startedAt ?? now,
        completedAt: status === "running" ? undefined : now,
        detail,
      }, ...items.filter((item) => item.id !== id)].slice(0, 6);
    });
    return id;
  }

  async function handleProactiveAction(action: BrainProactiveAction) {
    const prompt = action.prompt.trim();
    const activityId = recordProactiveActivity(action, "running");
    if (action.intent === "route" && action.route) {
      window.location.hash = action.route;
      recordProactiveActivity(action, "completed", action.route, activityId);
      return;
    }
    if (!prompt) {
      recordProactiveActivity(action, "failed", "empty prompt", activityId);
      return;
    }
    try {
      if (action.intent === "delegate") {
        await delegateMutation.mutateAsync(prompt);
        recordProactiveActivity(action, "completed", "agent", activityId);
      } else if (action.intent === "review") {
        const ok = await createActionItem(prompt);
        recordProactiveActivity(action, ok ? "completed" : "failed", "review", activityId);
      } else {
        await sendText(prompt);
        recordProactiveActivity(action, "completed", "chat", activityId);
      }
    } catch (error) {
      recordProactiveActivity(action, "failed", error instanceof Error ? error.message : String(error), activityId);
    }
  }

  return {
    messages,
    conversationId,
    draft,
    setDraft,
    imageData,
    setImageData,
    streaming,
    streamRef,
    proactiveActivities,
    send,
    sendText,
    runWebFallback,
    regenerate,
    createActionItem,
    handleProactiveAction,
    handleApprovalResolved,
    stopStreaming: () => abortRef.current?.abort(),
  };
}

function replaceTrailingAssistant(items: Message[], content: string): Message[] {
  const next = [...items];
  next[next.length - 1] = { role: "assistant", content };
  return next;
}
