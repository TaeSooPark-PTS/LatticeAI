import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import { screenApi, type ScreenView } from "@/api/screen";
import { t, type Language } from "@/i18n";
import "@/i18n/screen";
import { refusal } from "./refusal";

const STATE = ["screenState"];
const RETRY_MS = 5_000;

/** The newest state that the light at the top has received. */
export function useScreenState() {
  return useQuery<ScreenView | null>({ queryKey: STATE, queryFn: () => null, enabled: false, staleTime: Infinity }).data ?? null;
}

function useNewestState() {
  const client = useQueryClient();
  React.useEffect(() => {
    const leaving = new AbortController();
    let retry = 0;
    const follow = async (after?: number) => {
      const { ok, status, data } = await screenApi.view(after, leaving.signal);
      if (leaving.signal.aborted) return;
      if (ok) {
        client.setQueryData(STATE, data);
        if (data.seq !== undefined) return void follow(data.seq);
      } else if (status === 0 || status >= 500) {
        client.setQueryData(STATE, null);
      }
      retry = window.setTimeout(() => void follow(), RETRY_MS);
    };
    void follow();
    return () => {
      leaving.abort();
      window.clearTimeout(retry);
    };
  }, [client]);
}

function words(language: Language, seen: ScreenView): string[] {
  if (seen.stopped !== null) return [t(language, "screen.light.stopped")];
  const doing = [
    seen.control || seen.running ? t(language, "screen.light.control") : "",
    seen.capture ? t(language, "screen.light.capture") : "",
    seen.microphone ? t(language, "screen.light.microphone") : "",
    seen.recording === null ? "" : t(language, "screen.light.recording", { steps: seen.recording }),
  ].filter(Boolean);
  return doing.length ? doing : seen.watching ? [t(language, "screen.light.watching")] : [];
}

/** Shows what is read, heard and controlled on this computer the moment it happens, with one button that stops all of it. */
export function ScreenLight({ language }: { language: Language }) {
  useNewestState();
  const client = useQueryClient();
  const seen = useScreenState();
  const [trouble, setTrouble] = React.useState<string | null>(null);
  const said = seen ? words(language, seen) : [];
  if (!seen || !said.length) return null;
  const stopped = seen.stopped !== null;
  const change = async (work: Promise<ApiResult<ScreenView>>) => {
    const result = await work;
    setTrouble(result.ok ? null : refusal(language, result));
    if (result.ok) client.setQueryData(STATE, result.data);
  };
  return (
    <div className="screen-light" data-doing={stopped ? "stopped" : seen.control || seen.running ? "control" : "read"} role="group" aria-label={t(language, "screen.light")}>
      <span className="screen-light-dot" aria-hidden="true" />
      <span role="status">{said.join(" · ")}</span>
      {trouble ? <span role="alert">{trouble}</span> : null}
      <button type="button" onClick={() => void change(stopped ? screenApi.goOn() : screenApi.stop())}>
        {t(language, stopped ? "screen.goOn" : "screen.stop")}
      </button>
    </div>
  );
}
