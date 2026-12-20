import type { ModelFit } from "@/api/modelsFit";
import "@/i18n/studio";
import { t, type Language } from "@/i18n";

export function SpeculativeStatus({ language, state }: { language: Language; state: string }) {
  return <span className="studio-pill">{t(language, "studio.spec", { state: t(language, `studio.${state}`) })}</span>;
}

export function drafterStatus(spec: ModelFit["speculative"] | undefined) {
  if (!spec) return "unknown";
  if (!spec.engine_supports_dflash2) return "unsupported";
  return spec.drafter_available ? "ready" : "missing";
}
