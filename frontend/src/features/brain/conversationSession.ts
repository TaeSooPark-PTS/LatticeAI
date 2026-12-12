import { create } from "zustand";
import { useAppStore } from "@/store/appStore";
import type { Message } from "./types";

type ConversationSessionState = {
  scope: AbortController;
  messages: Message[];
  conversationId: string | null;
  preferLocalOnly: boolean;
  setMessages: (updater: Message[] | ((prev: Message[]) => Message[])) => void;
  setConversationId: (conversationId: string | null) => void;
  setPreferLocalOnly: (preferLocalOnly: boolean) => void;
  resetConversation: () => void;
};

export const useConversationSession = create<ConversationSessionState>((set, get) => ({
  scope: new AbortController(),
  messages: [],
  conversationId: null,
  preferLocalOnly: false,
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
  resetConversation: () => {
    useAppStore.getState().setActiveFiringTrace(null);
    get().scope.abort();
    set({ scope: new AbortController(), messages: [], conversationId: null, preferLocalOnly: false });
  },
}));
