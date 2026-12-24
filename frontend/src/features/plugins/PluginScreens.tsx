import * as React from "react";
import "@/i18n/plugins";
import "./plugins.css";
import { t, type Language } from "@/i18n";
import { asArray } from "@/lib/utils";
import { PluginFrame } from "./PluginFrame";
import { readPluginScreen } from "./pluginProtocol";

export default function PluginScreens({ plugins, language }: { plugins: unknown; language: Language }) {
  const [openId, setOpenId] = React.useState<string | null>(null);
  const screens = asArray<unknown>(plugins).flatMap((plugin) => {
    const result = readPluginScreen(plugin, window.location.origin);
    return result ? [result] : [];
  });
  const open = screens.flatMap((item) => (item.ok && item.screen.id === openId ? [item.screen] : []))[0];
  return (
    <div className="plugin-screens">
      <p>{t(language, "plugins.hint")}</p>
      <ul className="studio-row">
        {screens.map((item, index) => (
          <li key={index}>
            {item.ok ? (
              <button
                type="button"
                aria-expanded={openId === item.screen.id}
                onClick={() => setOpenId(openId === item.screen.id ? null : item.screen.id)}
              >
                {t(language, "plugins.open", { name: item.screen.name })}
              </button>
            ) : (
              <span>{t(language, `plugins.refused.${item.problem}`, { name: item.name })}</span>
            )}
          </li>
        ))}
      </ul>
      {open ? <PluginFrame key={open.id + open.ui.url} screen={open} /> : null}
    </div>
  );
}
