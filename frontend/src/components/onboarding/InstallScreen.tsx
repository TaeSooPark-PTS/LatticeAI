import * as React from "react";
import { CheckCircle2 } from "lucide-react";
import { latticeApi } from "@/api/client";
import { Button } from "@/components/ui/button";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { DownloadConsentPanel } from "./DownloadConsentPanel";
import { asRecord, formatStreamMetrics, type ApiData, type RecommendedModel } from "./recommendationModel";

export type InstallStage = "idle" | "install" | "download" | "validate" | "load" | "done" | "error";

export function InstallScreen({
  startNow = false,
  model,
  onBack,
  onComplete,
  onLater,
}: {
  startNow?: boolean;
  model: RecommendedModel;
  onBack: () => void;
  onComplete: () => void;
  onLater: () => void;
}) {
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const [busy, setBusy] = React.useState(false);
  const [stage, setStage] = React.useState<InstallStage>("idle");
  const [percent, setPercent] = React.useState(0);
  const [message, setMessage] = React.useState(t(language, "flow.install.wait"));
  const [error, setError] = React.useState<string | null>(null);
  const [metrics, setMetrics] = React.useState(() => formatStreamMetrics(null));
  const abortRef = React.useRef<AbortController | null>(null);
  const cancelledRef = React.useRef(false);

  const statusText = t(language, `flow.install.stage.${stage}`, { defaultValue: message });
  const activeFallbackRepo = metrics.fallbackRepo || model.loadId;
  const showFallbackNotice = Boolean(metrics.gatedFallback || model.gatedFallback);

  const requested = React.useRef(startNow && model.supported);
  React.useEffect(() => {
    if (requested.current) {
      requested.current = false;
      void start();
    }
  });

  function cancelInstall() {
    cancelledRef.current = true;
    abortRef.current?.abort();
    void latticeApi.unloadModel(model.loadId);
    setBusy(false);
    setStage("idle");
    setPercent(0);
    setMessage(t(language, "flow.install.cancelled"));
    setError(null);
  }

  async function start() {
    const controller = new AbortController();
    abortRef.current = controller;
    cancelledRef.current = false;
    setBusy(true);
    setError(null);
    setStage("install");
    setPercent(8);
    setMessage(t(language, "flow.install.prepare"));
    const result = await latticeApi.streamModelPrepare(
      { model: model.loadId, engine: model.engine || "local_mlx", allow_download: model.downloadRequired },
      {
        signal: controller.signal,
        onProgress: (event) => {
          const nextStage = friendlyInstallStage(String(event.stage || ""));
          setStage(nextStage);
          setPercent(Number(event.percent || percentForStage(nextStage)));
          setMessage(friendlyInstallMessage(event, nextStage, language));
          setMetrics(formatStreamMetrics(event));
        },
        onDone: () => {
          setStage("done");
          setPercent(100);
          setMessage(t(language, "flow.install.done"));
        },
        onError: (event) => {
          setStage("error");
          setError(consumerError(event, language));
        },
      },
    );
    if (cancelledRef.current) return;
    setBusy(false);
    if (result.ok) {
      setStage("done");
      setPercent(100);
      setMessage(t(language, "flow.install.done"));
      window.setTimeout(onComplete, 700);
    } else {
      setStage("error");
      setError(consumerError(result.data as ApiData, language));
    }
  }

  return (
    <div className="ritual-install">
      <header>
        <h1 className="ritual-title">{t(language, model.downloadRequired ? "flow.install.title" : "flow.install.title.ready")}</h1>
        <p className="ritual-subtitle">
          <strong>{model.shortName}</strong> — {model.reason}.
        </p>
      </header>

      <section className="ritual-card ritual-install-progress-unit" aria-label={statusText}>
        <div className="ritual-progress w-full">
          <div className="ritual-stage-list">
            {(["install", "download", "load", "validate"] as const).map((item) => (
              <div key={item} className={`ritual-stage ${installStepState(stage, item)}`}>
                <CheckCircle2 className="ritual-stage-icon" />
                <span>{installLabel(item, language, model)}</span>
              </div>
            ))}
          </div>

          <div className="ritual-bar">
            <span className={`ritual-bar-fill ${progressClass(percent)}`} />
          </div>
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground" data-testid="install-progress-metrics">
            <span data-testid="install-percent">{t(language, "flow.install.metrics.percent", { percent: Math.round(percent) })}</span>
            <div className="flex flex-wrap items-center gap-3">
              {metrics.bytesLabel ? (
                <span data-testid="install-bytes">{metrics.bytesLabel}</span>
              ) : null}
              {metrics.speedMbps ? (
                <span data-testid="install-speed">{t(language, "flow.install.metrics.speedMbps", { speed: metrics.speedMbps })}</span>
              ) : null}
              {metrics.etaSeconds !== null ? (
                <span data-testid="install-eta">{t(language, "flow.install.metrics.etaSeconds", { seconds: metrics.etaSeconds })}</span>
              ) : null}
            </div>
          </div>
          {metrics.currentFile ? (
            <div className="mt-1 truncate text-xs text-muted-foreground" data-testid="install-current-file">
              {metrics.currentFile}
            </div>
          ) : null}
          {showFallbackNotice ? (
            <div className="mt-2 text-xs text-muted-foreground" data-testid="install-fallback-notice">
              {t(language, "flow.install.fallbackNotice", { repo: activeFallbackRepo })}
            </div>
          ) : null}
        </div>

        <div className="ritual-status">
          {statusText}
          {mode === "advanced" && message !== statusText ? (
            <span className="ritual-status-raw block text-xs opacity-70 mt-1">{message}</span>
          ) : null}
        </div>
      </section>

      {error && (
        <div className="ritual-card ritual-error-card ritual-install-error" role="alert">
          {error}
          <div className="ritual-error-detail">{t(language, "flow.install.retry")}</div>
        </div>
      )}

      <details className="ritual-install-details">
        <summary className="cursor-pointer py-2 text-sm text-muted-foreground hover:text-foreground">
          {t(language, "flow.install.expectedTitle")} & {t(language, "flow.consent.readyTitle")}
        </summary>
        <div className="ritual-install-details-content flex flex-col gap-3 py-2">
          <section className="ritual-card ritual-expected-card" aria-label={t(language, "flow.install.expectedTitle")}>
            <div className="ritual-fact-label">{t(language, "flow.install.expectedTitle")}</div>
            <div className="ritual-time-estimate ritual-expected-line">{expectedLine(model, language)}</div>
            <ol className="ritual-timeline">
              {timelineSteps(model, language).map((step) => (
                <li key={step.key} className="ritual-timeline-step">
                  <span className="ritual-timeline-name">{step.name}</span>
                  <span className="ritual-timeline-time">{step.time}</span>
                </li>
              ))}
            </ol>
            <div className="ritual-muted-hint">{t(language, "flow.install.expectedCompletion")}</div>
          </section>

          <DownloadConsentPanel model={model} />

          <div className="ritual-card ritual-status-card">
            {t(language, model.downloadRequired ? "flow.install.note" : "flow.install.note.ready")}
          </div>

          <div className="ritual-local-note">
            {t(language, model.downloadRequired ? "flow.install.local" : "flow.install.local.ready")}
          </div>
        </div>
      </details>

      <div className="ritual-button-row">
        <Button variant="ghost" onClick={onBack} disabled={busy}>{t(language, "flow.install.back")}</Button>
        <Button variant="outline" onClick={onLater} disabled={busy}>{t(language, "flow.install.later")}</Button>
        {busy ? (
          <Button
            type="button"
            variant="outline"
            data-testid="install-cancel"
            onClick={cancelInstall}
          >
            {t(language, "flow.install.cancel")}
          </Button>
        ) : null}

        {stage !== "done" ? (
          <Button
            onClick={start}
            disabled={busy || !model.supported}
          >
            {busy ? t(language, "flow.install.busy") : t(language, model.downloadRequired ? "flow.install.start" : "flow.install.startReady")}
          </Button>
        ) : (
          <Button onClick={onComplete}>{t(language, "flow.install.enter")}</Button>
        )}
      </div>
    </div>
  );
}

function expectedLine(model: RecommendedModel, language: Language) {
  const response = model.estimatedFirstResponseSeconds;
  if (!model.downloadRequired || model.estimatedDownloadMinutes === 0) {
    return t(language, "flow.install.expected.ready", { response });
  }
  if (model.estimatedDownloadMinutes === null) {
    return t(language, "flow.install.expected.unknown", { response });
  }
  return t(language, "flow.install.expected", {
    download: t(language, "flow.recommend.minutes", { count: model.estimatedDownloadMinutes }),
    response,
  });
}

function timelineSteps(model: RecommendedModel, language: Language) {
  const downloadTime = model.downloadRequired && model.estimatedDownloadMinutes
    ? t(language, "flow.install.timelineApprox", {
        time: t(language, "flow.recommend.minutes", { count: model.estimatedDownloadMinutes }),
      })
    : t(language, "flow.install.timelineQuick");
  return [
    {
      key: "download",
      name: t(language, model.downloadRequired ? "flow.install.timelineStep.download" : "flow.install.timelineStep.ready"),
      time: downloadTime,
    },
    {
      key: "validate",
      name: t(language, "flow.install.timelineStep.validate"),
      time: t(language, "flow.install.timelineQuick"),
    },
    {
      key: "load",
      name: t(language, "flow.install.timelineStep.load"),
      time: t(language, "flow.install.timelineApprox", {
        time: `${model.estimatedFirstResponseSeconds}s`,
      }),
    },
  ];
}

function friendlyInstallStage(stage: string): InstallStage {
  if (/download|pull|weights/i.test(stage)) return "download";
  if (/smoke|validate|verify|test/i.test(stage)) return "validate";
  if (/load|ready/i.test(stage)) return "load";
  if (/done|complete/i.test(stage)) return "done";
  return "install";
}

export function percentForStage(stage: InstallStage) {
  if (stage === "install") return 20;
  if (stage === "download") return 55;
  if (stage === "load") return 82;
  if (stage === "validate") return 94;
  if (stage === "done") return 100;
  return 8;
}

function friendlyInstallMessage(event: ApiData, stage: InstallStage, language: Language) {
  const fallback = {
    install: t(language, "flow.install.prepare"),
    download: t(language, "flow.install.stage.download"),
    validate: t(language, "flow.install.stage.validate"),
    load: t(language, "flow.install.stage.load"),
    done: t(language, "flow.install.done"),
    idle: t(language, "flow.install.wait"),
    error: t(language, "flow.install.stage.error"),
  }[stage];
  return cleanConsumerText(String(event.user_message || event.message || fallback), language);
}

function installLabel(stage: "install" | "download" | "load" | "validate", language: Language, model: RecommendedModel) {
  if (stage === "download" && !model.downloadRequired) return t(language, "flow.install.step.ready");
  return t(language, `flow.install.step.${stage}`);
}

function progressClass(percent: number) {
  const step = Math.max(0, Math.min(100, Math.round(percent / 10) * 10));
  return `progress-${step}`;
}

function installStepState(current: InstallStage, item: "install" | "download" | "load" | "validate") {
  const order: InstallStage[] = ["idle", "install", "download", "load", "validate", "done"];
  const currentIndex = order.indexOf(current);
  const itemIndex = order.indexOf(item);
  if (current === "error") return "is-error";
  if (current === "done" || currentIndex > itemIndex) return "is-done";
  if (current === item) return "is-active";
  return "";
}

function consumerError(data: ApiData | unknown, language: Language) {
  const record = asRecord(data);
  const guidance = asArray<string>(record.recovery_guidance)
    .map((item) => cleanConsumerText(item, language))
    .filter(Boolean);
  const message = cleanConsumerText(
    String(record.user_message || record.reason || record.error || t(language, "flow.install.error.loadFailed")),
    language,
  );
  return [message, ...guidance.slice(0, 2)].join(" ");
}

function cleanConsumerText(value: string, language: Language) {
  return String(value || "")
    .replace(/gemma4_unified/gi, t(language, "flow.install.error.format"))
    .replace(/mlx[-_ ]?vlm|mlx[-_ ]?lm|local_mlx|\bmlx\b|\bgguf\b|\bollama\b|huggingface|hugging face/gi, t(language, "flow.install.error.localSupport"))
    .replace(/runtime/gi, t(language, "flow.install.error.support"))
    .replace(/No module named ['"][^'"]+['"]/gi, t(language, "flow.install.error.missingComponent"))
    .replace(/\s+/g, " ")
    .trim();
}
