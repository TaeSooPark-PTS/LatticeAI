import * as React from "react";
import "@/i18n/plugins";
import { runPluginAction } from "@/api/plugins";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { PluginBridge } from "./pluginBridge";
import { PLUGIN_PROTOCOL_VERSION, type PluginNotice, type PluginScreen } from "./pluginProtocol";

export const CONNECT_TIMEOUT_MS = 10_000;
const INITIAL_HEIGHT = 360;

type Status = "connecting" | "ready" | "timeout" | "navigated";

type RunAction = (action: string, input: Record<string, unknown>) => Promise<{ ok: boolean; data: unknown }>;

export function PluginFrame({ screen, run }: { screen: PluginScreen; run?: RunAction }) {
  const language = useAppStore((state) => state.language);
  const theme = useAppStore((state) => state.theme);
  const frame = React.useRef<HTMLIFrameElement>(null);
  const bridge = React.useRef<PluginBridge | null>(null);
  const [attempt, setAttempt] = React.useState(0);
  const [status, setStatus] = React.useState<Status>("connecting");
  const [height, setHeight] = React.useState(INITIAL_HEIGHT);
  const [notice, setNotice] = React.useState<PluginNotice | null>(null);

  React.useEffect(() => () => {
    bridge.current?.close();
    bridge.current = null;
  }, [attempt]);

  React.useEffect(() => {
    if (status !== "connecting") return;
    const timer = window.setTimeout(() => {
      bridge.current?.close();
      setStatus("timeout");
    }, CONNECT_TIMEOUT_MS);
    return () => window.clearTimeout(timer);
  }, [status, attempt]);

  React.useEffect(() => {
    bridge.current?.pushContext();
  }, [language, theme]);

  function connect() {
    if (bridge.current) {
      bridge.current.close();
      setStatus("navigated");
      return;
    }
    bridge.current = new PluginBridge(frame.current!.contentWindow!, {
      actions: screen.actions,
      context: () => {
        const current = useAppStore.getState();
        return {
          version: PLUGIN_PROTOCOL_VERSION,
          pluginId: screen.id,
          permissions: screen.permissions,
          language: current.language,
          theme: current.theme,
        };
      },
      resize: setHeight,
      notify: setNotice,
      runAction: run ?? ((action, input) => runPluginAction({ plugin_id: screen.id, action, input })),
      connected: () => setStatus("ready"),
    });
  }

  function reload() {
    setStatus("connecting");
    setNotice(null);
    setAttempt((value) => value + 1);
  }

  const stopped = status === "timeout" || status === "navigated";
  const shown = stopped ? null : notice;
  return (
    <section className="plugin-slot" aria-label={t(language, "plugins.slot", { name: screen.name })}>
      <p role="status" data-level={shown?.level}>
        {shown
          ? t(language, "plugins.notice", { name: screen.name, message: shown.message })
          : t(language, `plugins.status.${status}`)}
      </p>
      {stopped ? (
        <button type="button" className="studio-pill" onClick={reload}>{t(language, "plugins.reload")}</button>
      ) : (
        <iframe
          key={attempt}
          ref={frame}
          src={screen.ui.url}
          title={t(language, "plugins.slot", { name: screen.name })}
          sandbox="allow-scripts"
          referrerPolicy="no-referrer"
          style={{ height }}
          onLoad={connect}
        />
      )}
    </section>
  );
}
