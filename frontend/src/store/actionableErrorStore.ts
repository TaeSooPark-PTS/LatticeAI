import { create } from "zustand";
import type { ActionableError } from "@/api/actionable";

export type RetryHandler = () => void | Promise<void>;

type ActionableErrorState = {
  error: ActionableError | null;
  retry: RetryHandler | null;
  show: (error: ActionableError, retry?: RetryHandler | null) => void;
  clear: () => void;
};

export const useActionableErrorStore = create<ActionableErrorState>((set) => ({
  error: null,
  retry: null,
  show: (error, retry = null) => set({ error, retry }),
  clear: () => set({ error: null, retry: null }),
}));

export function showActionableError(error: ActionableError, retry?: RetryHandler | null) {
  useActionableErrorStore.getState().show(error, retry ?? null);
}
