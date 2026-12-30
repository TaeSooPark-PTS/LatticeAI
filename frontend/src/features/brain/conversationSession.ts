import { create } from "zustand";
import { useAppStore } from "@/store/appStore";
import type { Message } from "./types";

type ConversationSessionState = {
  scope: AbortController;
  messages: Message[];
  conversationId: string | null;
  preferLocalOnly: boolean;
  webFallbackSession: boolean;
  draft: string;
  imageData: string | null;
  setDraft: (draft: string) => void;
  setImageData: (imageData: string | null) => void;
  setMessages: (updater: Message[] | ((prev: Message[]) => Message[])) => void;
  setConversationId: (conversationId: string | null) => void;
  setPreferLocalOnly: (preferLocalOnly: boolean) => void;
  setWebFallbackSession: (webFallbackSession: boolean) => void;
  resetConversation: () => void;
};

export const useConversationSession = create<ConversationSessionState>((set, get) => ({
  scope: new AbortController(),
  messages: [],
  conversationId: null,
  preferLocalOnly: false,
  webFallbackSession: false,
  draft: "",
  imageData: null,
  setDraft: (draft) => set({ draft }),
  setImageData: (imageData) => set({ imageData }),
  setMessages: (updater) =>
    set((state) => ({
      messages: typeof updater === "function" ? updater(state.messages) : updater,
    })),
  setConversationId: (conversationId) =>
    set((state) => {
      if (state.conversationId && state.conversationId !== conversationId) {
        useAppStore.getState().setActiveFiringTrace(null);
      }
      return { conversationId };
    }),
  setPreferLocalOnly: (preferLocalOnly) => set({ preferLocalOnly }),
  setWebFallbackSession: (webFallbackSession) => set({ webFallbackSession }),
  resetConversation: () => {
    useAppStore.getState().setActiveFiringTrace(null);
    get().scope.abort();
    set({
      scope: new AbortController(),
      messages: [],
      conversationId: null,
      preferLocalOnly: false,
      webFallbackSession: false,
    });
  },
}));
