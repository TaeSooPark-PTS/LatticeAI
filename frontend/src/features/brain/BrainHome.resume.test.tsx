import { act, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { latticeApi } from "@/api/client";
import { ok, renderPage } from "@/test/renderPage";
import { useAppStore } from "@/store/appStore";
import { BrainHome } from "./BrainHome";
import { useConversationSession } from "./conversationSession";

beforeEach(() => {
  vi.restoreAllMocks();
  useConversationSession.getState().resetConversation();
  useAppStore.setState({ language: "ko", pendingConversationId: null, workspaceId: null });
});

describe("BrainHome pending conversation", () => {
  it("loads each conversation another screen asks for, once", async () => {
    useAppStore.getState().setPendingConversationId("c7");
    renderPage(<BrainHome brainState="idle" intensity={0.6} onBrainChange={() => {}} />);
    const load = vi.spyOn(latticeApi, "conversation").mockResolvedValue(
      ok({ messages: [{ role: "user", content: "예산 회의 내용" }] }) as never,
    );
    useAppStore.getState().setPendingConversationId("c8");

    expect(await screen.findByText("예산 회의 내용")).toBeTruthy();
    await waitFor(() => expect(useConversationSession.getState().conversationId).toBe("c8"));
    expect(load.mock.calls).toEqual([["c7", expect.any(AbortSignal)], ["c8", expect.any(AbortSignal)]]);
    expect(useAppStore.getState().pendingConversationId).toBeNull();
  });
  it("discards a delayed conversation after switching workspaces", async () => {
    useAppStore.setState({ workspaceId: "personal" });
    renderPage(<BrainHome brainState="idle" intensity={0.6} onBrainChange={() => {}} />);
    let complete!: (value: Awaited<ReturnType<typeof latticeApi.conversation>>) => void;
    const delayed = new Promise<Awaited<ReturnType<typeof latticeApi.conversation>>>((resolve) => { complete = resolve; });
    const load = vi.spyOn(latticeApi, "conversation").mockReturnValue(delayed);
    await act(async () => { useAppStore.getState().setPendingConversationId("personal-chat"); });
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    await act(async () => {
      useAppStore.setState({ workspaceId: "organization" });
      useAppStore.setState({ workspaceId: "personal" });
      complete(ok({ messages: [{ role: "user", content: "Stale conversation" }] }) as never);
    });
    expect(load.mock.calls[0]?.[1]?.aborted).toBe(true);
    expect(useConversationSession.getState().messages).toEqual([]);
    expect(useConversationSession.getState().conversationId).toBeNull();
  });
});
