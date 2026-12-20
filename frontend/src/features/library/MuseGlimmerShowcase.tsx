import "@/i18n/studio";
import { useEffect, useState } from "react";
import { checkModelFit, museId } from "@/api/modelsFit";
import { t, type Language } from "@/i18n";
import { StudioObject } from "../spatial/StudioObject";
import { ModelFitIndicator } from "./ModelFitIndicator";
import { drafterStatus, SpeculativeStatus } from "./SpeculativeStatus";

export function MuseGlimmerShowcase({ language, onPrepare, busy, active, consent, children }: {
  language: Language;
  onPrepare?: () => void;
  busy?: boolean;
  consent?: boolean;
  children?: React.ReactNode;
  active?: boolean;
}) {
  const [fit, setFit] = useState<Awaited<ReturnType<typeof checkModelFit>>>();
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let current = true;
    setFit(undefined);
    void checkModelFit({ model_id: museId }).then(result => {
      if (current) setFit(result);
    });
    return () => { current = false; };
  }, [attempt, active]);
  const data = fit?.data;
  const state = drafterStatus(data?.speculative);
  const vision = data?.multimodal?.status;
  const title = t(language, "studio.muse");
  return (
    <section className="studio-card muse-showcase" aria-label={title}>
      <StudioObject asset="brain-core" label={t(language, "studio.license")} active={active} />
      <div className="muse-plan">
        <h2>{title}</h2>
        <p>{t(language, "studio.context")}</p>
        <ModelFitIndicator language={language} result={fit} />
        <div className="studio-row">
          <SpeculativeStatus language={language} state={state} />
          <span className="studio-pill">{t(language, "studio.vision", { state: t(language, `studio.${vision || "unknown"}`) })}</span>
        </div>
        <div className="studio-row">
          {children}
          {onPrepare && <button disabled={busy || active || (!data?.plan && !consent)} onClick={onPrepare}>
            {t(language, active ? "studio.active" : data?.plan ? "studio.load" : "studio.install")}
          </button>}
          <button disabled={!fit} onClick={() => retry(attempt + 1)}>{t(language, "studio.check")}</button>
        </div>
      </div>
    </section>
  );
}
