import { getPackRun, sendPackFile, startPack, type PackError, type PackRun, type SentFile, type InputSlot } from "@/api/packs";
import { mediaTypeFor, needsConversion } from "./mediaTypes";

export const LOOK_MS = 400;
const CONVERTER = "data-parquet";

const rest = (ms: number) => new Promise((done) => window.setTimeout(done, ms));

async function finished(id: string): Promise<PackRun | null> {
  for (;;) {
    const seen = await getPackRun(id);
    if (!seen.ok) return null;
    if (seen.data.run.status !== "running") return seen.data.run;
    await rest(LOOK_MS);
  }
}

type Sent = { file: SentFile } | { error: Partial<PackError> };

/** Sends a file for one slot. A table goes through the converter when the pack reads only Arrow. */
export async function sendTo(slot: InputSlot, file: File, order: { locale: string; utc_offset_minutes: number }): Promise<Sent> {
  const convert = needsConversion(file, slot.media_types);
  const type = mediaTypeFor(file, convert ? ["application/*", "text/*"] : slot.media_types);
  const kept = await sendPackFile(new File([file], file.name, { type }));
  if (!kept.ok) return { error: { message: kept.error } };
  if (!convert) return { file: { slot: slot.slot, file: kept.data.file } };
  const started = await startPack(CONVERTER, { ...order, action: "convert", input: { format: "arrow" }, files: [{ slot: "files", file: kept.data.file }] });
  if (!started.ok) return { error: { code: "converter", message: started.error } };
  const run = await finished(started.data.run);
  if (run?.result?.files.length) return { file: { slot: slot.slot, run: run.id, index: 0 } };
  return { error: run?.error ?? { code: "not_found" } };
}
