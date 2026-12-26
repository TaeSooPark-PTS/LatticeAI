import type { SpeechModel } from "@/api/speech";

export type Choice = { activity: string; recognizer: string; synthesizer: string | null; handsFree: boolean };

const understands = (model: SpeechModel, language: string) => model.languages.includes(language);

export function choose(models: SpeechModel[], language: string): Choice | null {
  const usable = models.filter((model) => model.installed);
  const recognizer = usable.filter((model) => model.kind === "recognition" && understands(model, language)).sort((a, b) => b.bytes - a.bytes)[0];
  if (!recognizer) return null;
  const activity = usable.find((model) => model.kind === "voice_activity");
  const voice = usable.find((model) => model.kind === "synthesis" && understands(model, language));
  return { activity: activity?.name ?? "level", recognizer: recognizer.name, synthesizer: voice?.name ?? null, handsFree: Boolean(activity) };
}

export function readable(markdown: string): string {
  return markdown
    .replace(/```[\s\S]*?(```|$)/g, " ")
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s*(#+|[-*+]|>)\s+/gm, "")
    .replace(/[*`]+/g, "")
    .replace(/[_|]+/g, " ")
    .replace(/[ \t]+/g, " ")
    .trim()
    .slice(0, 20_000);
}

export function localTime(time: Date): string {
  const minutes = -time.getTimezoneOffset();
  const two = (value: number) => String(Math.floor(value)).padStart(2, "0");
  const shifted = new Date(time.getTime() + minutes * 60_000).toISOString().slice(0, 19);
  return `${shifted}${minutes < 0 ? "-" : "+"}${two(Math.abs(minutes) / 60)}:${two(Math.abs(minutes) % 60)}`;
}

export function troubleKey(error: unknown): string {
  const name = error instanceof Error ? error.name : "";
  if (name === "NotAllowedError") return "voice.trouble.permission";
  if (name === "NotFoundError") return "voice.trouble.device";
  if (name === "EncodingError") return "voice.trouble.file";
  if (error instanceof Error && error.message === "too-long") return "voice.trouble.long";
  if (error instanceof Error && error.message === "no-system-sound") return "voice.trouble.system";
  return "voice.trouble.start";
}
