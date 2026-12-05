import type { components } from "./openapi";
import { t, type Language } from "@/i18n";
import "@/i18n/actionable";

export type ActionableError = components["schemas"]["HarnessActionableError"];
export type ActionCode = ActionableError["code"];
export type RemediationAction = ActionableError["action"];
export type RecommendedModel = components["schemas"]["HarnessRecommendedModel"];
export type SetupJob = components["schemas"]["HarnessSetupJob"];
export type LocalizedText = components["schemas"]["HarnessLocalizedText"];

const ACTION_CODES = new Set<string>([
  "caption_model_unavailable",
  "image_gen_model_unavailable",
  "vision_model_unavailable",
  "embedding_model_unavailable",
  "reranker_model_unavailable",
  "tcc_permission_denied",
  "backend_offline",
  "insufficient_disk_space",
  "insufficient_memory",
  "sandbox_denied",
  "policy_denied",
  "rate_limited",
  "network_unavailable",
  "kill_switch_engaged",
  "admin_required",
  "download_failed",
  "checksum_mismatch",
  "download_cancelled",
  "model_too_large",
  "invalid_request",
  "output_unverified",
  "inference_failed",
  "storage_failed",
  "internal",
]);

const REMEDIATION_ACTIONS = new Set<string>([
  "install_caption_model",
  "install_image_gen_model",
  "install_vision_model",
  "install_embedding_model",
  "install_reranker_model",
  "open_permission_settings",
  "reconnect_backend",
  "free_disk_space",
  "free_memory",
  "review_policy",
  "retry",
  "retry_later",
  "check_network",
  "release_kill_switch",
  "sign_in_as_admin",
  "change_request",
]);

const INSTALL_ACTIONS = new Set<RemediationAction>([
  "install_caption_model",
  "install_image_gen_model",
  "install_vision_model",
  "install_embedding_model",
  "install_reranker_model",
]);

export function isInstallAction(action: RemediationAction): boolean {
  return INSTALL_ACTIONS.has(action);
}

export function readLocalizedText(value: unknown): LocalizedText | undefined {
  if (!value || typeof value !== "object") return undefined;
  const record = value as Record<string, unknown>;
  if (typeof record.en !== "string" || typeof record.ko !== "string") return undefined;
  return {
    key: typeof record.key === "string" ? record.key : "",
    en: record.en,
    ko: record.ko,
  };
}

export function pickLocalizedText(value: unknown, language: Language): string | null {
  const text = readLocalizedText(value);
  if (!text) return null;
  const picked = (language === "ko" ? text.ko : text.en).trim();
  return picked || null;
}

export function extractActionableError(payload: unknown): ActionableError | null {
  if (!payload || typeof payload !== "object") return null;
  const record = payload as Record<string, unknown>;
  const code = typeof record.code === "string" ? record.code : "";
  const action = typeof record.action === "string" ? record.action : "";
  if (!ACTION_CODES.has(code) || !REMEDIATION_ACTIONS.has(action)) {
    return record.detail && typeof record.detail === "object" ? extractActionableError(record.detail) : null;
  }
  const explanation = readLocalizedText(record.explanation);
  const recommended = Array.isArray(record.recommended_models)
    ? (record.recommended_models as RecommendedModel[])
    : [];
  const steps = Array.isArray(record.remediation_steps)
    ? record.remediation_steps.filter((item): item is string => typeof item === "string")
    : [];
  return {
    code: code as ActionCode,
    action: action as RemediationAction,
    message: typeof record.message === "string" ? record.message : "",
    remediation_steps: steps,
    recommended_models: recommended,
    retryable: Boolean(record.retryable),
    action_target: typeof record.action_target === "string" ? record.action_target : null,
    detail: typeof record.detail === "string" ? record.detail : undefined,
    error: typeof record.error === "string" ? record.error : undefined,
    ...(explanation ? { explanation } : {}),
  };
}

export function localizeActionableTitle(error: ActionableError, language: Language): string {
  return t(language, `actionable.code.${error.code}.title`, {
    defaultValue: t(language, "actionable.code.internal.title"),
  });
}

export function localizeActionableBody(error: ActionableError, language: Language): string {
  const explained = pickLocalizedText(error.explanation, language);
  if (explained) return explained;
  return t(language, `actionable.code.${error.code}.body`, {
    defaultValue: t(language, "actionable.code.internal.body"),
  });
}

export function localizeActionableStep(error: ActionableError, language: Language): string | null {
  const key = `actionable.code.${error.code}.step`;
  const localized = t(language, key, { defaultValue: "" });
  return localized || null;
}

export function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let idx = 0;
  while (value >= 1024 && idx < units.length - 1) {
    value /= 1024;
    idx += 1;
  }
  return `${idx === 0 ? Math.round(value) : value.toFixed(1)} ${units[idx]}`;
}
