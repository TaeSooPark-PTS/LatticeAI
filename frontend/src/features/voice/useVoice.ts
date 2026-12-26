import * as React from "react";
import type { Language } from "@/i18n";
import { listSpeechModels } from "@/api/speech";
import { openMicrophone, openSpeaker, type Microphone, type Speaker } from "./audio";
import { choose, readable, troubleKey, type Choice } from "./choose";
import { openLink, TALK, type Link, type VoiceEvent } from "./link";

export type VoiceView = {
  phase: "off" | "setup" | "starting" | "on";
  handsFree: boolean;
  hearing: boolean;
  playing: boolean;
  stopped: boolean;
  stable: string;
  partial: string;
  reading: string | null;
  notice: string | null;
};
export type Voice = VoiceView & {
  start: () => Promise<void>;
  end: () => void;
  hold: (down: boolean) => void;
  goOn: () => void;
  hush: () => void;
  tell: (text: string) => void;
};

const off: VoiceView = { phase: "off", handsFree: false, hearing: false, playing: false, stopped: false, stable: "", partial: "", reading: null, notice: null };

type Open = { link: Link; microphone: Microphone; speaker: Speaker; choice: Choice };

export function useVoice({ language, conversationId, streaming, answer, onHeard, onSay, onInterrupt }: {
  language: Language;
  conversationId: string | null;
  streaming: boolean;
  answer: string | null;
  onHeard?: (text: string) => string | null;
  onSay: (text: string) => void;
  onInterrupt: () => void;
}): Voice {
  const [view, setView] = React.useState(off);
  const [said, setSaid] = React.useState<string | null>(null);
  const open = React.useRef<Open | null>(null);
  const attempt = React.useRef(0);
  const answers = React.useRef(0);
  const expecting = React.useRef(false);
  const latest = React.useRef({ onHeard, onSay, onInterrupt });
  latest.current = { onHeard, onSay, onInterrupt };
  const change = React.useCallback((next: Partial<VoiceView>) => setView((now) => ({ ...now, ...next })), []);

  const close = React.useCallback((notice: string | null) => {
    attempt.current += 1;
    const parts = open.current;
    open.current = null;
    expecting.current = false;
    parts?.link.close();
    parts?.microphone.close();
    parts?.speaker.close();
    setSaid(null);
    setView({ ...off, notice });
  }, []);

  React.useEffect(() => () => close(null), [close]);

  const hear = React.useCallback((event: VoiceEvent, speaker: Speaker) => {
    switch (event.event) {
      case "speech_started":
        speaker.cut(event.audio_epoch);
        expecting.current = false;
        change({ hearing: true, stable: "", partial: "", reading: null, notice: null });
        latest.current.onInterrupt();
        break;
      case "speech_suspected":
        speaker.hold(true);
        break;
      case "speech_dismissed":
        speaker.hold(false);
        break;
      case "speech_ended":
        change({ hearing: false });
        break;
      case "partial":
        change({ stable: event.stable, partial: `${event.stable}${event.tentative}` });
        break;
      case "segment": {
        change({ stable: event.text, partial: event.text });
        const text = event.text.trim();
        if (event.command.command === "stop" || !text) break;
        setSaid(latest.current.onHeard ? latest.current.onHeard(text) : text);
        break;
      }
      case "stopped":
        change({ stopped: true });
        break;
      case "released":
        change({ stopped: false });
        break;
      case "hush":
        speaker.cut();
        break;
      case "revoke":
        speaker.cut(event.audio_epoch);
        if (event.reason !== "silenced" && event.receipts.length) change({ notice: "voice.disclosed" });
        break;
      case "failed":
        if (event.what === "listen") close("voice.trouble.start");
        else change({ notice: event.what === "speak" ? "voice.trouble.speak" : "voice.trouble.hear" });
        break;
      case "deafened":
        close("voice.deafened");
        break;
      case "ended":
        close(event.unexpected ? "voice.trouble.ended" : null);
        break;
    }
  }, [change, close]);

  const start = React.useCallback(async () => {
    close(null);
    const mine = attempt.current;
    const current = () => attempt.current === mine;
    change({ phase: "starting" });
    const models = (await listSpeechModels()).data;
    if (!current()) return;
    const choice = models.available ? choose(models.models, language) : null;
    if (!choice) {
      setView({ ...off, phase: "setup" });
      return;
    }
    const opened: Array<{ close: () => void }> = [];
    try {
      const speaker = await openSpeaker((playing) => change({ playing }));
      opened.push(speaker);
      const link = await openLink({ onEvent: (event) => hear(event, speaker), onSound: speaker.play, onClose: () => close("voice.trouble.ended") });
      opened.push(link);
      const microphone = await openMicrophone((samples) => link.sound(TALK, samples));
      opened.push(microphone);
      if (!current()) throw new Error("closed");
      open.current = { link, microphone, speaker, choice };
      link.ask({ type: "listen", activity: choice.activity, recognizer: choice.recognizer, language, echo: choice.handsFree ? "system" : "push_to_talk" });
      change({ phase: "on", handsFree: choice.handsFree });
    } catch (error) {
      opened.forEach((part) => part.close());
      if (current()) close(troubleKey(error));
    }
  }, [change, close, hear, language]);

  const tell = React.useCallback((text: string) => {
    const parts = open.current;
    if (!text || !parts?.choice.synthesizer) return;
    answers.current += 1;
    change({ reading: text });
    parts.link.ask({
      type: "speak", answer: `answer-${answers.current}`, conversation_id: conversationId, synthesizer: parts.choice.synthesizer,
      text, language, rate: parts.speaker.rate,
    });
  }, [change, conversationId, language]);

  const wasStreaming = React.useRef(false);
  React.useEffect(() => {
    const finished = wasStreaming.current && !streaming;
    wasStreaming.current = streaming;
    if (!finished || !expecting.current) return;
    expecting.current = false;
    tell(readable(answer ?? ""));
  }, [answer, streaming, tell]);

  React.useEffect(() => {
    if (!said || streaming) return;
    setSaid(null);
    expecting.current = true;
    latest.current.onSay(said);
  }, [said, streaming]);

  return {
    ...view,
    start,
    tell,
    end: () => close(null),
    hold(down) {
      open.current?.link.ask({ type: "talk_key", down });
    },
    goOn() {
      open.current?.link.ask({ type: "go_on" });
    },
    hush() {
      open.current?.speaker.cut();
      open.current?.link.ask({ type: "silence" });
    },
  };
}
