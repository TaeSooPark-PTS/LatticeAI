import * as React from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  Loader2,
  RefreshCw,
  Settings,
  ShieldAlert,
  ShieldCheck,
  X,
} from "lucide-react";

import {
  formatBytesCompact,
  isInstallAction,
  localizeActionableBody,
  localizeActionableStep,
  localizeActionableTitle,
  type ActionableError,
  type RecommendedModel,
  type SetupJob,
} from "@/api/actionable";
import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import "@/i18n/actionable";
import { useFocusTrap } from "@/lib/useFocusTrap";
import { useActionableErrorStore } from "@/store/actionableErrorStore";
import { useAppStore } from "@/store/appStore";

export type ActionableErrorDialogProps = {
  error: ActionableError | null;
  open?: boolean;
  language?: Language;
  pollIntervalMs?: number;
  onClose: () => void;
  onRetry?: (() => void | Promise<void>) | null;
  onOpenSettings?: (target: string) => void;
};

type DialogPhase =
  | { kind: "idle" }
  | { kind: "installing"; modelId: string; job: SetupJob | null; cancelling: boolean }
  | { kind: "retrying" }
  | { kind: "working"; label: string }
  | { kind: "notice"; text: string; tone: "info" | "error" };

function defaultNavigate(target: string) {
  if (target.startsWith("#/")) {
    window.location.hash = target.slice(1);
    return;
  }
  if (target.startsWith("/")) {
    window.location.hash = target;
    return;
  }
  window.open(target, "_blank", "noopener,noreferrer");
}

function phaseLabel(phase: SetupJob["phase"] | undefined, language: Language): string {
  if (!phase) return t(language, "actionable.phase.queued");
  return t(language, `actionable.phase.${phase}`, {
    defaultValue: t(language, "actionable.phase.downloading"),
  });
}

export function ActionableErrorDialog({
  error,
  open,
  language: languageProp,
  pollIntervalMs = 250,
  onClose,
  onRetry,
  onOpenSettings,
}: ActionableErrorDialogProps) {
  const storeLanguage = useAppStore((state) => state.language);
  const language = languageProp ?? storeLanguage;
  const visible = Boolean(error) && (open ?? true);

  const [activeError, setActiveError] = React.useState<ActionableError | null>(error);
  const [selectedModelId, setSelectedModelId] = React.useState<string>("");
  const [phase, setPhase] = React.useState<DialogPhase>({ kind: "idle" });
  const mountedRef = React.useRef(true);
  const pollTimerRef = React.useRef<number | null>(null);

  React.useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (pollTimerRef.current !== null) {
        window.clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
    };
  }, []);

  React.useEffect(() => {
    setActiveError(error);
    setSelectedModelId(error?.recommended_models?.[0]?.id ?? "");
    setPhase({ kind: "idle" });
    if (pollTimerRef.current !== null) {
      window.clearTimeout(pollTimerRef.current);
      pollTimerRef.current = null;
    }
  }, [error]);

  const busy = phase.kind === "installing" || phase.kind === "retrying" || phase.kind === "working";
  const handleClose = React.useCallback(() => {
    if (busy) return;
    if (pollTimerRef.current !== null) {
      window.clearTimeout(pollTimerRef.current);
      pollTimerRef.current = null;
    }
    onClose();
  }, [busy, onClose]);

  const trapRef = useFocusTrap<HTMLDivElement>(handleClose);

  const runRetry = React.useCallback(async () => {
    if (!onRetry) {
      onClose();
      return;
    }
    setPhase({ kind: "retrying" });
    try {
      await onRetry();
      if (mountedRef.current) {
        setPhase({ kind: "idle" });
        onClose();
      }
    } catch {
      if (mountedRef.current) {
        setPhase({
          kind: "notice",
          text: t(language, "actionable.code.internal.body"),
          tone: "error",
        });
      }
    }
  }, [language, onClose, onRetry]);

  const finishJob = React.useCallback(
    async (job: SetupJob) => {
      if (!mountedRef.current) return;
      if (job.phase === "done") {
        await runRetry();
        return;
      }
      if (job.error) {
        setActiveError(job.error);
        setPhase({ kind: "idle" });
        return;
      }
      const fallbackCode = job.phase === "cancelled" ? "download_cancelled" : "download_failed";
      setActiveError({
        code: fallbackCode,
        action: "retry",
        message: "",
        remediation_steps: [],
        recommended_models: error?.recommended_models ?? [],
        retryable: true,
        action_target: null,
      });
      setPhase({ kind: "idle" });
    },
    [error?.recommended_models, runRetry],
  );

  const pollProgress = React.useCallback(
    (modelId: string) => {
      const tick = async () => {
        if (!mountedRef.current) return;
        const result = await latticeApi.setupProgress(modelId);
        if (!mountedRef.current) return;
        const job = result.ok ? result.data?.job ?? null : null;
        if (!job) {
          setPhase({
            kind: "notice",
            text: t(language, "actionable.code.download_failed.body"),
            tone: "error",
          });
          return;
        }
        setPhase((previous) => ({
          kind: "installing",
          modelId,
          job,
          cancelling: previous.kind === "installing" ? previous.cancelling : false,
        }));
        if (job.finished) {
          await finishJob(job);
          return;
        }
        pollTimerRef.current = window.setTimeout(() => {
          void tick();
        }, pollIntervalMs);
      };
      pollTimerRef.current = window.setTimeout(() => {
        void tick();
      }, pollIntervalMs);
    },
    [finishJob, language, pollIntervalMs],
  );

  const startInstall = React.useCallback(async () => {
    const targetId = selectedModelId || activeError?.recommended_models?.[0]?.id;
    if (!targetId) return;
    setPhase({ kind: "installing", modelId: targetId, job: null, cancelling: false });
    const response = await latticeApi.setupModel({
      recommended: targetId,
      background: true,
      activate: true,
    });
    if (!mountedRef.current) return;
    if (!response.ok) {
      if (response.actionable) {
        setActiveError(response.actionable);
        setPhase({ kind: "idle" });
      } else {
        setPhase({
          kind: "notice",
          text: t(language, "actionable.code.download_failed.body"),
          tone: "error",
        });
      }
      return;
    }
    const payload = response.data;
    if (payload && "job" in payload && payload.job) {
      setPhase({ kind: "installing", modelId: targetId, job: payload.job, cancelling: false });
      if (payload.job.finished) {
        await finishJob(payload.job);
      } else {
        pollProgress(targetId);
      }
      return;
    }
    await runRetry();
  }, [activeError?.recommended_models, finishJob, language, pollProgress, runRetry, selectedModelId]);

  const cancelInstall = React.useCallback(async () => {
    if (phase.kind !== "installing") return;
    setPhase({ ...phase, cancelling: true });
    const response = await latticeApi.cancelModelSetup(phase.modelId);
    if (!mountedRef.current) return;
    const job = response.ok ? response.data?.job ?? null : null;
    if (job?.finished) {
      if (pollTimerRef.current !== null) {
        window.clearTimeout(pollTimerRef.current);
        pollTimerRef.current = null;
      }
      await finishJob(job);
    }
  }, [finishJob, phase]);

  const handleNonModelAction = React.useCallback(async () => {
    if (!activeError) return;
    if (activeError.action === "open_permission_settings") {
      const target =
        activeError.action_target ||
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
      if (onOpenSettings) onOpenSettings(target);
      else defaultNavigate(target);
      setPhase({
        kind: "notice",
        text: t(language, "actionable.dialog.permissionOpened"),
        tone: "info",
      });
      return;
    }
    if (activeError.action === "review_policy") {
      const target = activeError.action_target || "#/system";
      if (onOpenSettings) onOpenSettings(target);
      else defaultNavigate(target);
      onClose();
      return;
    }
    if (activeError.action === "reconnect_backend") {
      setPhase({ kind: "working", label: t(language, "actionable.button.reconnecting") });
      const health = await latticeApi.health();
      if (!mountedRef.current) return;
      if (health.ok) {
        await runRetry();
      } else {
        setPhase({
          kind: "notice",
          text: t(language, "actionable.dialog.stillOffline"),
          tone: "error",
        });
      }
      return;
    }
    if (activeError.action === "release_kill_switch") {
      setPhase({ kind: "working", label: t(language, "actionable.button.releasing") });
      const released = await latticeApi.harnessKill(false);
      if (!mountedRef.current) return;
      if (released.ok) {
        await runRetry();
      } else {
        setPhase({
          kind: "notice",
          text: t(language, "actionable.code.kill_switch_engaged.body"),
          tone: "error",
        });
      }
      return;
    }
    await runRetry();
  }, [activeError, language, onClose, onOpenSettings, runRetry]);

  if (!visible || !activeError) return null;

  const installMode = isInstallAction(activeError.action);
  const models: RecommendedModel[] = activeError.recommended_models ?? [];
  const title = localizeActionableTitle(activeError, language);
  const body = localizeActionableBody(activeError, language);
  const step = localizeActionableStep(activeError, language);
  const canDownload = installMode && models.length > 0;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-xs"
      role="presentation"
      data-testid="actionable-error-backdrop"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) handleClose();
      }}
    >
      <div
        ref={trapRef}
        className="w-full max-w-md rounded-xl border border-border bg-card p-5 text-card-foreground shadow-xl"
        role="dialog"
        aria-modal="true"
        aria-label={t(language, "actionable.dialog.aria")}
        data-testid="actionable-error-dialog"
        data-error-code={activeError.code}
      >
        <div className="flex items-start justify-between gap-3">
          <div className="flex items-start gap-2.5">
            <span className="mt-0.5 rounded-lg bg-amber-500/15 p-1.5 text-amber-600 dark:text-amber-400">
              {installMode ? (
                <Download className="h-4 w-4" aria-hidden="true" />
              ) : (
                <AlertTriangle className="h-4 w-4" aria-hidden="true" />
              )}
            </span>
            <div>
              <h2 className="text-base font-semibold leading-snug" data-testid="actionable-error-title">
                {title}
              </h2>
              <p className="mt-1 text-sm text-muted-foreground" data-testid="actionable-error-body">
                {body}
              </p>
            </div>
          </div>
          <button
            type="button"
            className="rounded-md p-1 text-muted-foreground hover:bg-muted disabled:opacity-40"
            aria-label={t(language, "actionable.button.close")}
            disabled={busy}
            onClick={handleClose}
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        {phase.kind === "installing" ? (
          <InstallProgressView
            language={language}
            job={phase.job}
            cancelling={phase.cancelling}
            onCancel={() => void cancelInstall()}
          />
        ) : phase.kind === "retrying" ? (
          <div
            className="mt-4 flex items-center gap-2 rounded-lg border border-border bg-background/60 p-3 text-sm"
            role="status"
            data-testid="actionable-error-retrying"
          >
            <Loader2 className="h-4 w-4 animate-spin text-primary" aria-hidden="true" />
            <span>{t(language, "actionable.dialog.retrying")}</span>
          </div>
        ) : (
          <>
            {canDownload ? (
              <div className="mt-4 space-y-2" role="radiogroup" aria-label={t(language, "actionable.dialog.modelsLabel")}>
                {models.map((model) => {
                  const selected = (selectedModelId || models[0]?.id) === model.id;
                  return (
                    <label
                      key={model.id}
                      className={`flex cursor-pointer items-center justify-between gap-3 rounded-lg border p-3 text-sm transition-colors ${
                        selected ? "border-primary bg-primary/5" : "border-border bg-background/50 hover:bg-muted/40"
                      }`}
                      data-testid={`actionable-model-${model.id}`}
                    >
                      <span className="flex items-center gap-2.5 min-w-0">
                        <input
                          type="radio"
                          name="actionable-recommended-model"
                          checked={selected}
                          onChange={() => setSelectedModelId(model.id)}
                        />
                        <span className="min-w-0">
                          <span className="block truncate font-medium">{model.name}</span>
                          {model.license ? (
                            <span className="block text-xs text-muted-foreground">{model.license}</span>
                          ) : null}
                        </span>
                      </span>
                      <Badge variant="muted">{model.size_hint}</Badge>
                    </label>
                  );
                })}
                <div className="flex items-center gap-1.5 pt-1 text-xs text-muted-foreground">
                  <ShieldCheck className="h-3.5 w-3.5 shrink-0 text-emerald-600 dark:text-emerald-400" aria-hidden="true" />
                  <span>{t(language, "actionable.dialog.sha256Note")}</span>
                </div>
                {onRetry ? (
                  <p className="text-xs text-muted-foreground">{t(language, "actionable.dialog.autoRetryNote")}</p>
                ) : null}
              </div>
            ) : step ? (
              <div
                className="mt-4 rounded-lg border border-border bg-background/60 p-3 text-sm text-muted-foreground"
                data-testid="actionable-error-step"
              >
                {step}
              </div>
            ) : null}

            {phase.kind === "notice" ? (
              <div
                className={`mt-3 rounded-lg border p-2.5 text-xs ${
                  phase.tone === "error"
                    ? "border-destructive/40 bg-destructive/10 text-destructive"
                    : "border-border bg-muted/50 text-muted-foreground"
                }`}
                role={phase.tone === "error" ? "alert" : "status"}
                data-testid="actionable-error-notice"
              >
                {phase.text}
              </div>
            ) : null}

            <div className="mt-5 flex flex-wrap items-center justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                data-testid="actionable-close-button"
                onClick={handleClose}
              >
                {t(language, "actionable.button.close")}
              </Button>
              {canDownload ? (
                <Button
                  type="button"
                  size="sm"
                  disabled={busy}
                  data-testid="actionable-download-button"
                  onClick={() => void startInstall()}
                >
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  {t(language, "actionable.button.downloadAndUse")}
                </Button>
              ) : (
                <NonModelActionButtons
                  error={activeError}
                  language={language}
                  working={phase.kind === "working" ? phase.label : null}
                  hasRetry={Boolean(onRetry)}
                  onPrimary={() => void handleNonModelAction()}
                  onRetry={() => void runRetry()}
                />
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}

function InstallProgressView({
  language,
  job,
  cancelling,
  onCancel,
}: {
  language: Language;
  job: SetupJob | null;
  cancelling: boolean;
  onCancel: () => void;
}) {
  const percent = Math.max(0, Math.min(100, job?.percent ?? 0));
  const bytesDone = job?.bytes_done ?? 0;
  const bytesTotal = job?.bytes_total ?? 0;
  const verifying = job?.phase === "verifying";
  const done = job?.phase === "done";

  return (
    <div className="mt-4 space-y-3" data-testid="actionable-install-progress">
      <div className="flex items-center justify-between gap-2 text-sm">
        <span className="flex items-center gap-2 font-medium" data-testid="actionable-install-phase">
          {done ? (
            <CheckCircle2 className="h-4 w-4 text-emerald-600" aria-hidden="true" />
          ) : verifying ? (
            <ShieldCheck className="h-4 w-4 text-primary" aria-hidden="true" />
          ) : (
            <Loader2 className="h-4 w-4 animate-spin text-primary" aria-hidden="true" />
          )}
          {phaseLabel(job?.phase, language)}
        </span>
        <span className="text-xs text-muted-foreground" data-testid="actionable-install-percent">
          {percent}%
        </span>
      </div>
      <div className="h-2 overflow-hidden rounded-full bg-muted">
        <div
          className="h-full bg-primary transition-all"
          style={{ width: `${Math.max(percent, 4)}%` }}
        />
      </div>
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
        <span className="truncate">{job?.file ?? ""}</span>
        {bytesTotal > 0 ? (
          <span data-testid="actionable-install-bytes">
            {formatBytesCompact(bytesDone)} / {formatBytesCompact(bytesTotal)}
          </span>
        ) : null}
      </div>
      <div className="flex justify-end pt-1">
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={cancelling || done}
          data-testid="actionable-cancel-button"
          onClick={onCancel}
        >
          {cancelling
            ? t(language, "actionable.button.cancelling")
            : t(language, "actionable.button.cancel")}
        </Button>
      </div>
    </div>
  );
}

function NonModelActionButtons({
  error,
  language,
  working,
  hasRetry,
  onPrimary,
  onRetry,
}: {
  error: ActionableError;
  language: Language;
  working: string | null;
  hasRetry: boolean;
  onPrimary: () => void;
  onRetry: () => void;
}) {
  if (error.action === "open_permission_settings") {
    return (
      <>
        {hasRetry ? (
          <Button type="button" variant="outline" size="sm" data-testid="actionable-retry-button" onClick={onRetry}>
            <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            {t(language, "actionable.button.retry")}
          </Button>
        ) : null}
        <Button type="button" size="sm" data-testid="actionable-primary-button" onClick={onPrimary}>
          <Settings className="h-3.5 w-3.5" aria-hidden="true" />
          {t(language, "actionable.button.openPermissions")}
        </Button>
      </>
    );
  }
  if (error.action === "reconnect_backend") {
    return (
      <Button type="button" size="sm" disabled={Boolean(working)} data-testid="actionable-primary-button" onClick={onPrimary}>
        <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
        {working ?? t(language, "actionable.button.reconnect")}
      </Button>
    );
  }
  if (error.action === "review_policy") {
    return (
      <Button type="button" size="sm" data-testid="actionable-primary-button" onClick={onPrimary}>
        <ShieldAlert className="h-3.5 w-3.5" aria-hidden="true" />
        {t(language, "actionable.button.reviewPolicy")}
      </Button>
    );
  }
  if (error.action === "release_kill_switch") {
    return (
      <Button type="button" size="sm" disabled={Boolean(working)} data-testid="actionable-primary-button" onClick={onPrimary}>
        <ShieldAlert className="h-3.5 w-3.5" aria-hidden="true" />
        {working ?? t(language, "actionable.button.releaseKillSwitch")}
      </Button>
    );
  }
  if (error.retryable && hasRetry) {
    return (
      <Button type="button" size="sm" data-testid="actionable-retry-button" onClick={onRetry}>
        <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
        {t(language, "actionable.button.retry")}
      </Button>
    );
  }
  return null;
}

export function UnavailableModelDialog(props: ActionableErrorDialogProps) {
  return <ActionableErrorDialog {...props} />;
}

export function ActionableErrorHost() {
  const error = useActionableErrorStore((state) => state.error);
  const retry = useActionableErrorStore((state) => state.retry);
  const clear = useActionableErrorStore((state) => state.clear);
  return <ActionableErrorDialog error={error} onClose={clear} onRetry={retry} />;
}
