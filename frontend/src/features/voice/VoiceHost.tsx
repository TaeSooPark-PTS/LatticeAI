import * as React from "react";
import { t, type Language } from "@/i18n";
import "@/i18n/voice";
import { scrollPage } from "@/lib/pageScroll";
import { useConversationSession } from "@/features/brain/conversationSession";
import { commandIn, mayBeAnswer, type SpokenCommand } from "./commands";
import { useVoiceSession, type Waiting } from "./session";
import { useVoice } from "./useVoice";
import { VoiceCaptions } from "./VoiceCaptions";

const LISTED = 3;

function go(target: string) {
  window.location.hash = target;
}

function showWaiting() {
  const inChat = useConversationSession.getState().messages.some((message) => message.approval?.status === "pending");
  go(inChat ? "/brain" : "/review");
}

function listed(language: Language, waiting: Waiting[]): string {
  const names = waiting.slice(0, LISTED).map((item, index) => `${index + 1}. ${item.label}`).join(" ");
  return t(language, "voice.did.waiting", { count: waiting.length, names });
}

async function settle(language: Language, approve: boolean, nth: number | null): Promise<string> {
  const { waiting } = useVoiceSession.getState();
  if (!waiting.length) {
    showWaiting();
    return t(language, "voice.did.nothingHere");
  }
  if (nth === null && waiting.length > 1) return `${listed(language, waiting)} ${t(language, "voice.did.which")}`;
  const item = waiting[(nth ?? 1) - 1];
  if (!item) return listed(language, waiting);
  const settled = await item.settle(approve).catch(() => "failed" as const);
  const outcome = settled === "done" ? (approve ? "voice.did.approved" : "voice.did.declined") : settled === "press" ? "voice.did.press" : "voice.did.failed";
  return t(language, outcome, { name: item.label });
}

export default function VoiceHost({ language }: { language: Language }) {
  const chat = useVoiceSession((state) => state.chat);
  const [result, setResult] = React.useState<string | null>(null);

  function say(text: string) {
    useVoiceSession.setState({ said: text });
    if (!useVoiceSession.getState().chat) go("/brain");
  }

  async function follow(command: Exclude<SpokenCommand, { do: "summarize" }>): Promise<string | null> {
    switch (command.do) {
      case "go":
        go(command.target);
        return null;
      case "back":
        window.history.back();
        return null;
      case "down":
      case "up":
        scrollPage(command.do);
        return null;
      case "waiting": {
        const { waiting } = useVoiceSession.getState();
        if (waiting.length) return listed(language, waiting);
        showWaiting();
        return t(language, "voice.did.nothingHere");
      }
      case "help":
        return t(language, "voice.did.help");
      case "end":
        voice.end();
        return null;
      default:
        return settle(language, command.do === "approve", command.nth);
    }
  }

  function tell(told: string) {
    setResult(told);
    voice.tell(told);
  }

  const voice = useVoice({
    language,
    conversationId: chat?.conversationId ?? null,
    streaming: chat?.streaming ?? false,
    answer: chat?.answer ?? null,
    onSay: say,
    onInterrupt: () => useVoiceSession.getState().chat?.interrupt(),
    onHeard(text) {
      setResult(null);
      const command = commandIn(text);
      if (!command) {
        if (!useVoiceSession.getState().waiting.length || !mayBeAnswer(text)) return text;
        tell(t(language, "voice.did.again"));
        return null;
      }
      if (command.do === "summarize") return t(language, chat?.answer ? "voice.ask.summary" : "voice.ask.recent");
      void follow(command).then((told) => told && tell(told));
      return null;
    },
  });

  const first = React.useRef(voice.start);
  React.useEffect(() => void first.current(), []);
  React.useEffect(() => useVoiceSession.setState({ voice }));
  React.useEffect(() => () => useVoiceSession.setState({ voice: null, wanted: false, said: null }), []);

  return <VoiceCaptions language={language} voice={voice} result={result} controls={!chat} />;
}
