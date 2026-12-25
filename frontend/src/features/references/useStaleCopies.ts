import * as React from "react";
import { referencesApi, type StaleCopies, type StaleCopy } from "@/api/references";
import { useAppStore } from "@/store/appStore";

export const RETRY_MS = 30_000;

export function useStaleCopies(enabled = true) {
  const workspace = useAppStore((state) => state.workspaceId);
  const [found, setFound] = React.useState<StaleCopies | null>(null);
  const [failed, setFailed] = React.useState(false);
  const [asked, again] = React.useReducer((count: number) => count + 1, 0);

  React.useEffect(() => setFound(null), [workspace]);

  React.useEffect(() => {
    if (!enabled) return undefined;
    const stop = new AbortController();
    let timer = 0;
    const listen = async (after: number | null) => {
      if (stop.signal.aborted) return;
      const answer = await referencesApi.stale(after, stop.signal);
      if (stop.signal.aborted) return;
      if (!answer.ok) {
        timer = window.setTimeout(() => void listen(null), RETRY_MS);
        return;
      }
      setFound((last) => (last?.version === answer.data.version && after !== null ? last : answer.data));
      void listen(answer.data.version);
    };
    void listen(null);
    return () => {
      stop.abort();
      window.clearTimeout(timer);
    };
  }, [enabled, workspace, asked]);

  const settle = async (run: () => Promise<{ ok: boolean }>) => {
    const { ok } = await run();
    setFailed(!ok);
    again();
    return ok;
  };
  return {
    found,
    failed,
    keep: (copy: StaleCopy) => settle(() => referencesApi.keep(copy, found?.version ?? 0)),
    forget: (copy: StaleCopy) => settle(() => referencesApi.forget(copy)),
  };
}
