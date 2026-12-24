import * as React from "react";
import { Mic, MicOff, Play, VolumeX } from "lucide-react";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import "@/i18n/voice";
import type { Voice } from "./useVoice";

const SpeechModels = React.lazy(() => import("./SpeechModels"));

function status(voice: Voice): string {
  if (voice.phase === "starting") return "voice.state.starting";
  if (voice.stopped) return "voice.state.stopped";
  if (voice.hearing) return "voice.state.hearing";
  if (voice.playing) return "voice.state.speaking";
  return voice.handsFree ? "voice.state.listening" : "voice.state.hold";
}

export function VoiceControl({ language, voice }: { language: Language; voice: Voice }) {
  const running = voice.phase === "on" || voice.phase === "starting";
  return (
    <div className="flex flex-wrap items-center gap-2" role="group" aria-label={t(language, "voice.group")}>
      <Button size="sm" variant="outline" aria-pressed={running} onClick={() => (voice.phase === "off" ? void voice.start() : voice.end())}>
        {running ? <MicOff className="h-4 w-4" aria-hidden="true" /> : <Mic className="h-4 w-4" aria-hidden="true" />}
        {t(language, voice.phase === "off" ? "voice.start" : "voice.end")}
      </Button>
      {voice.phase === "on" && !voice.handsFree ? (
        <Button
          size="sm"
          onPointerDown={() => voice.hold(true)}
          onPointerUp={() => voice.hold(false)}
          onPointerCancel={() => voice.hold(false)}
          onPointerLeave={() => voice.hold(false)}
          onKeyDown={(event) => { if (event.key === " " && !event.repeat) voice.hold(true); }}
          onKeyUp={(event) => { if (event.key === " ") voice.hold(false); }}
          onBlur={() => voice.hold(false)}
        >
          {t(language, "voice.hold")}
        </Button>
      ) : null}
      {voice.playing ? <Button size="sm" variant="outline" onClick={voice.hush}><VolumeX className="h-4 w-4" aria-hidden="true" />{t(language, "voice.hush")}</Button> : null}
      {voice.stopped ? <Button size="sm" onClick={voice.goOn}><Play className="h-4 w-4" aria-hidden="true" />{t(language, "voice.goOn")}</Button> : null}
      {running ? <span role="status" className="text-xs text-muted-foreground">{t(language, status(voice))}</span> : null}
      {voice.partial ? <span className="text-xs">{voice.partial}</span> : null}
      {voice.notice ? <span role="alert" className="text-xs text-destructive">{t(language, voice.notice)}</span> : null}
      {voice.phase === "setup" ? <div className="max-h-64 w-full overflow-y-auto text-left"><React.Suspense fallback={null}><SpeechModels /></React.Suspense></div> : null}
    </div>
  );
}
