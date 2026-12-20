import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import type { ModelFit } from "@/api/modelsFit";
import type { ApiResult } from "@/api/base";

const metrics = ["weights_bytes", "drafter_bytes", "kv_bytes", "headroom_bytes"] as const;

export function ModelFitIndicator({ language, result }: { language: Language; result?: ApiResult<ModelFit> }) {
  const fit = result?.data;
  const status = fit?.plan
    ? fit.plan.context_tokens < 32768 ? "limited" : "fits"
    : ["model_too_large", "insufficient_memory"].includes(String(result?.actionable?.code)) ? "insufficient" : "unknown";
  return (
    <div aria-live="polite">
      <strong>{t(language, `studio.${status}`)}</strong>
      {fit?.plan && <span> · {t(language, "studio.tokens", { count: fit.plan.context_tokens })}</span>}
      {fit?.memory && <dl className="fit-memory">
        {metrics.map(key => <div key={key}>
          <dt>{t(language, `studio.${key}`)}</dt>
          <dd>{t(language, "studio.size", { size: (fit.memory[key] / 2 ** 30).toFixed(2) })}</dd>
        </div>)}
      </dl>}
    </div>
  );
}
