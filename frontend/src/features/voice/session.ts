import * as React from "react";
import { create } from "zustand";
import type { Voice } from "./useVoice";

export type Settled = "done" | "press" | "failed";
export type Waiting = { id: string; label: string; settle: (approve: boolean) => Promise<Settled> };
type SpokenChat = { ready: boolean; streaming: boolean; answer: string | null; conversationId: string | null; send: (text: string) => void; interrupt: () => void };

type VoiceSession = {
  wanted: boolean;
  voice: Voice | null;
  chat: SpokenChat | null;
  said: string | null;
  waiting: Waiting[];
};

const nothing: VoiceSession = { wanted: false, voice: null, chat: null, said: null, waiting: [] };

export const useVoiceSession = create<VoiceSession>(() => nothing);

export function resetVoiceSession() {
  useVoiceSession.setState(nothing);
}

const unused = () => undefined;
const quiet: Voice = {
  phase: "off", handsFree: false, hearing: false, playing: false, stopped: false, stable: "", partial: "", reading: null, notice: null,
  start: async () => useVoiceSession.setState({ wanted: true }),
  end: unused, hold: unused, goOn: unused, hush: unused, tell: unused,
};

export function useSharedVoice(): Voice {
  return useVoiceSession((state) => state.voice) ?? quiet;
}

export function useSpokenChat({ ready, streaming, answer, conversationId, send, interrupt }: SpokenChat) {
  const latest = React.useRef({ send, interrupt });
  latest.current = { send, interrupt };
  React.useEffect(() => {
    useVoiceSession.setState({
      chat: { ready, streaming, answer, conversationId, send: (text) => latest.current.send(text), interrupt: () => latest.current.interrupt() },
    });
  }, [answer, conversationId, ready, streaming]);
  React.useEffect(() => () => useVoiceSession.setState({ chat: null }), []);
  const said = useVoiceSession((state) => state.said);
  React.useEffect(() => {
    if (!said || !ready || streaming) return;
    useVoiceSession.setState({ said: null });
    latest.current.send(said);
  }, [ready, said, streaming]);
}

export function useWaitingForVoice(id: string, label: string, pending: boolean, settle: Waiting["settle"]) {
  const latest = React.useRef(settle);
  latest.current = settle;
  React.useEffect(() => {
    if (!pending) return;
    const mine: Waiting = { id, label, settle: (approve) => latest.current(approve) };
    useVoiceSession.setState((state) => ({ waiting: [...state.waiting, mine] }));
    return () => useVoiceSession.setState((state) => ({ waiting: state.waiting.filter((item) => item !== mine) }));
  }, [id, label, pending]);
}
