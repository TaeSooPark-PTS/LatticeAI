import { useEffect, useState } from "react";
import { checkModelFit, museId, type ModelFit } from "@/api/modelsFit";
import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import { drafterStatus, SpeculativeStatus } from "../library/SpeculativeStatus";

export function ActiveModelIndicator({ language, modelName, runtime }: {
  language: Language; modelName: string; runtime?: unknown;
}) {
  const model = runtime as { current?: string; context_tokens?: number; speculative?: { active: boolean; plan?: { kind: string } } } | undefined;
  const spec = model?.speculative;
  const [fit, setFit] = useState<ModelFit>();
  const muse = model?.current === museId;
  useEffect(() => {
    if (!muse) return;
    const controller = new AbortController();
    void checkModelFit({ model_id: museId }, controller.signal).then(result => setFit(result.data));
    return () => controller.abort();
  }, [muse]);
  const context = model?.context_tokens;
  const planned = muse && fit?.plan;
  return (
    <div className="studio-row active-model">
      <strong className="brain-model-pill">{modelName}</strong>
      {spec?.plan?.kind === "dflash2" && <SpeculativeStatus language={language} state={spec.active ? "active" : "ready"} />}
      {muse && !spec && <SpeculativeStatus language={language} state={drafterStatus(fit?.speculative)} />}
      <span>{!context && planned
        ? t(language, "studio.planned", { count: planned.context_tokens })
        : t(language, "studio.tokens", { count: context ?? "—" })}</span>
    </div>
  );
}
