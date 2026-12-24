import { t, type Language } from "@/i18n";
import type { SyncState } from "./useBoardSync";

export function BoardSyncNotice({ state, language, resolve }: {
  state: SyncState;
  language: Language;
  resolve: (choice: "ask" | "theirs" | "mine") => Promise<void>;
}) {
  if (state === "off") return null;
  const button = (choice: "ask" | "theirs" | "mine", label: string) => (
    <button type="button" onClick={() => void resolve(choice)}>{t(language, label)}</button>
  );
  return (
    <div className="studio-row" data-testid="canvas-sync" data-state={state}>
      <span>{t(language, `canvas.sync.${state}`)}</span>
      {state === "failed" ? button("ask", "canvas.sync.retry") : null}
      {state === "conflict" ? (
        <>
          {button("theirs", "canvas.sync.theirs")}
          {button("mine", "canvas.sync.mine")}
        </>
      ) : null}
    </div>
  );
}
