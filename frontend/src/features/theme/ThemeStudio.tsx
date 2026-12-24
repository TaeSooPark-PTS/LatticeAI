import * as React from "react";
import "@/i18n/theme";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { useAppearance } from "./appearance";
import { contrastIssues, fromHex, toHex } from "./color";
import { PALETTE_IDS, PALETTES } from "./palettes";
import {
  LAYOUT_PRESETS,
  MAX_BUNDLE_BYTES,
  normalizeColor,
  parseThemeBundle,
  serializeThemeBundle,
  THEME_SCHEMA,
  THEME_TOKENS,
  type BundleResult,
  type ThemeBundle,
  type ThemeToken,
  type TokenMap,
} from "./themeBundle";

const EDITABLE = [
  "bg", "surface", "fg", "fg-muted", "primary", "border", "success", "warning", "danger",
] as const satisfies readonly ThemeToken[];

function currentTokens(): Required<TokenMap> {
  const styles = getComputedStyle(document.documentElement);
  return Object.fromEntries(
    THEME_TOKENS.map((token) => [
      token,
      normalizeColor(styles.getPropertyValue(`--${token}`).trim()) ?? "0 0% 50%",
    ]),
  ) as Required<TokenMap>;
}

function paletteOf(bundle: ThemeBundle | null): string {
  if (!bundle || !Object.keys(bundle.modes).length) return "default";
  return PALETTE_IDS.find((id) => JSON.stringify(PALETTES[id]) === JSON.stringify(bundle.modes)) ?? "custom";
}

function download(bundle: ThemeBundle) {
  const url = URL.createObjectURL(new Blob([serializeThemeBundle(bundle)], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = "lattice-theme.json";
  link.click();
  URL.revokeObjectURL(url);
}

function Choices({ label, options, value, onChange }: {
  label: string;
  options: Array<{ id: string; label: string }>;
  value: string;
  onChange: (id: string) => void;
}) {
  const name = React.useId();
  return (
    <fieldset className="theme-choices">
      <legend>{label}</legend>
      {options.map((option) => (
        <label key={option.id}>
          <input
            type="radio"
            name={name}
            checked={value === option.id}
            onChange={() => onChange(option.id)}
          />
          {option.label}
        </label>
      ))}
    </fieldset>
  );
}

export default function ThemeStudio({ language }: { language: Language }) {
  const theme = useAppStore((state) => state.theme);
  const revision = useAppStore((state) => state.paletteRevision);
  const { bundle, saved, apply, setLayout } = useAppearance();
  const [failure, setFailure] = React.useState<Extract<BundleResult, { ok: false }> | null>(null);
  const tokens = React.useMemo(currentTokens, [theme, revision]);
  const palette = paletteOf(bundle);
  const issues = contrastIssues(tokens, 4.5);
  const layout = bundle?.layout ?? "standard";
  const base: ThemeBundle = bundle ?? { schema: THEME_SCHEMA, name: "Lattice", modes: {} };

  const choosePalette = (id: string) => {
    const preset = PALETTE_IDS.find((item) => item === id);
    const keep = layout === "standard" ? {} : { layout };
    if (preset) apply({ schema: THEME_SCHEMA, name: t("en", `theme.palette.${id}`), modes: PALETTES[preset], ...keep });
    else setLayoutOnly();
  };
  const setLayoutOnly = () =>
    apply(layout === "standard" ? null : { schema: THEME_SCHEMA, name: "Lattice", modes: {}, layout });
  const edit = (token: ThemeToken, hex: string) =>
    apply({
      ...base,
      name: t("en", "theme.palette.custom"),
      modes: { ...base.modes, [theme]: { ...base.modes[theme], [token]: fromHex(hex) } },
    });
  const importFile = async (file: File) => {
    const result: BundleResult = file.size > MAX_BUNDLE_BYTES
      ? { ok: false, problem: "size", at: "" }
      : parseThemeBundle(await file.text());
    setFailure(result.ok ? null : result);
    if (result.ok) apply(result.bundle);
  };

  return (
    <section className="studio-card spatial-settings theme-studio" aria-labelledby="theme-studio-title">
      <h2 id="theme-studio-title">{t(language, "theme.title")}</h2>
      <p>{t(language, "theme.hint")}</p>
      <Choices
        label={t(language, "theme.palette")}
        value={palette}
        onChange={choosePalette}
        options={["default", ...PALETTE_IDS, ...(palette === "custom" ? ["custom"] : [])].map((id) => ({
          id,
          label: id === "custom" && bundle ? bundle.name : t(language, `theme.palette.${id}`),
        }))}
      />
      <Choices
        label={t(language, "theme.layout")}
        value={layout}
        onChange={(id) => setLayout(LAYOUT_PRESETS.find((preset) => preset === id)!)}
        options={LAYOUT_PRESETS.map((id) => ({ id, label: t(language, `theme.layout.${id}`) }))}
      />
      <fieldset className="theme-choices">
        <legend>{t(language, `theme.colors.${theme}`)}</legend>
        {EDITABLE.map((token) => (
          <label key={token}>
            <input type="color" value={toHex(tokens[token])} onChange={(event) => edit(token, event.target.value)} />
            {t(language, `theme.token.${token}`)}
          </label>
        ))}
      </fieldset>
      {issues.length ? (
        <div role="status">
          <strong>{t(language, "theme.contrast.low")}</strong>
          <ul>
            {issues.map(({ ink, surface, ratio }) => (
              <li key={ink}><code>{ink}</code> / <code>{surface}</code> {ratio.toFixed(1)}:1</li>
            ))}
          </ul>
        </div>
      ) : (
        <p role="status">{t(language, "theme.contrast.ok")}</p>
      )}
      <div className="studio-row">
        <button type="button" disabled={!bundle} onClick={() => download(base)}>{t(language, "theme.export")}</button>
        <label>
          {t(language, "theme.import")}
          <input
            type="file"
            accept="application/json,.json"
            onChange={(event) => {
              const file = event.target.files?.[0];
              event.target.value = "";
              if (file) void importFile(file);
            }}
          />
        </label>
        <button type="button" disabled={!bundle} onClick={() => apply(null)}>{t(language, "theme.reset")}</button>
      </div>
      {failure ? (
        <p role="alert">
          {t(language, `theme.error.${failure.problem}`)} {failure.at ? <code>{failure.at}</code> : null}
        </p>
      ) : null}
      {saved ? null : <p role="alert">{t(language, "theme.error.storage")}</p>}
    </section>
  );
}
