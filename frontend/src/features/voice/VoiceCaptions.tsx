import * as React from "react";
import { createPortal } from "react-dom";
import { t, type Language } from "@/i18n";
import { VoiceControl } from "./VoiceControl";
import type { Voice } from "./useVoice";

const SHOWN_MS = 6_000;

function useFading(text: string, held: boolean): boolean {
  const [gone, setGone] = React.useState<string | null>(null);
  React.useEffect(() => {
    setGone(null);
    if (!text || held) return;
    const timer = window.setTimeout(() => setGone(text), SHOWN_MS);
    return () => window.clearTimeout(timer);
  }, [held, text]);
  return Boolean(text) && gone !== text;
}

export function VoiceCaptions({ language, voice, result, controls }: { language: Language; voice: Voice; result: string | null; controls: boolean }) {
  const reading = voice.playing ? voice.reading : null;
  const fresh = useFading(`${voice.partial}\n${result ?? ""}`.trim(), voice.hearing || voice.playing);
  const heard = fresh && voice.partial;
  const told = fresh && result;
  const captioned = voice.phase === "on" && Boolean(heard || told || reading);
  const controlled = controls && (voice.phase !== "off" || Boolean(voice.notice));
  if (!captioned && !controlled) return null;
  return createPortal(
    <section className="voice-captions" aria-label={t(language, "voice.captions")}>
      {captioned && heard ? (
        <p className="voice-captions-heard">
          <span>{voice.stable}</span>
          <span data-tentative="">{voice.partial.slice(voice.stable.length)}</span>
        </p>
      ) : null}
      {captioned && told ? <p role="status">{result}</p> : null}
      {captioned && !told && reading ? <p className="voice-captions-read">{reading}</p> : null}
      {controlled ? <VoiceControl language={language} voice={voice} /> : null}
    </section>,
    document.body,
  );
}
