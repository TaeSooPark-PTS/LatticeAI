import * as React from "react";
import { listPackRuns, type InputSlot, type PackFile } from "@/api/packs";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { accepts } from "./mediaTypes";

export type Picked = { run: string; index: number };
export type Result = Picked & { pack: string; file: PackFile };

const same = (one: Picked, other: Picked) => one.run === other.run && one.index === other.index;

/** The files that earlier runs of this person made, newest first. `turn` asks for them again. */
export function useEarlierResults(turn: unknown): Result[] {
  const [results, setResults] = React.useState<Result[]>([]);
  React.useEffect(() => {
    let gone = false;
    void listPackRuns().then((answer) => {
      if (gone || !answer.ok) return;
      setResults(answer.data.runs.flatMap((run) => run.files.map((file, index) => ({ run: run.id, index, pack: run.pack, file }))));
    });
    return () => { gone = true; };
  }, [turn]);
  return results;
}

/** Offers the results that fit a slot in place of a file from the disk. */
export function EarlierResults({ slot, results, picked, onPick }: { slot: InputSlot; results: Result[]; picked: Picked[]; onPick: (picked: Picked[]) => void }) {
  const language = useAppStore((state) => state.language);
  const fitting = results.filter((result) => accepts(slot.media_types, result.file.media_type));
  if (!fitting.length) return null;
  return (
    <fieldset className="flex max-h-40 flex-col gap-1 overflow-auto rounded-md border border-border p-2 text-sm">
      <legend className="px-1 text-xs text-muted-foreground">{t(language, "packs.earlier")}</legend>
      {fitting.map((result) => {
        const { run, index } = result;
        const checked = picked.some((one) => same(one, result));
        const others = slot.many ? picked.filter((one) => !same(one, result)) : [];
        return (
          <label key={`${run}-${index}`} className="flex items-center gap-2">
            <input type="checkbox" checked={checked} onChange={() => onPick(checked ? others : [...others, { run, index }])} />
            <span className="min-w-0 break-words">{result.file.name} <span className="text-xs text-muted-foreground">{result.pack}</span></span>
          </label>
        );
      })}
    </fieldset>
  );
}
