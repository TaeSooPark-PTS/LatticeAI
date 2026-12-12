import { del, get, post } from "./base";

export type CloudProviderMode = "api_key" | "cli_oauth" | "none";

export type CloudProviderConfigInput = {
  mode: CloudProviderMode;
  provider?: string;
  api_key?: string;
  base_url?: string;
  model?: string;
  allow_file_fallback?: boolean;
};

export type CloudKeyLocation = "keychain" | "file" | "none";

export type CloudKeyStorage = {
  location: CloudKeyLocation;
  keychain_available: boolean;
  file_permissions: string | null;
  cleanup: {
    state: "clean" | "pending";
    pending: number;
    last_error: string | null;
  };
};

export type CloudProviderStatus = {
  configured: boolean;
  mode: CloudProviderMode | string;
  provider: string;
  model: string;
  detail?: string | null;
  verified?: boolean | null;
  key_storage?: CloudKeyStorage;
};

const SECRET_LIKE = /(sk-[A-Za-z0-9_-]{4,}|bearer\s+\S+|api[_-]?key\s*[:=]\s*\S+)/gi;

function scrubSecrets(text: string): string {
  return text.replace(SECRET_LIKE, "[redacted]");
}

export function normalizeKeyStorage(value: unknown): CloudKeyStorage | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const record = value as Record<string, unknown>;
  const location = record.location;
  if (location !== "keychain" && location !== "file" && location !== "none") return undefined;
  const cleanupRaw = record.cleanup && typeof record.cleanup === "object" && !Array.isArray(record.cleanup)
    ? record.cleanup as Record<string, unknown>
    : {};
  const pending = typeof cleanupRaw.pending === "number" && Number.isFinite(cleanupRaw.pending)
    ? Math.max(0, Math.floor(cleanupRaw.pending))
    : 0;
  const lastError = typeof cleanupRaw.last_error === "string" && cleanupRaw.last_error.trim()
    ? scrubSecrets(cleanupRaw.last_error.trim())
    : null;
  return {
    location,
    keychain_available: record.keychain_available === true,
    file_permissions: typeof record.file_permissions === "string" ? record.file_permissions : null,
    cleanup: {
      state: pending > 0 || cleanupRaw.state === "pending" ? "pending" : "clean",
      pending,
      last_error: lastError,
    },
  };
}

function withKeyStorage(status: CloudProviderStatus, raw: unknown): CloudProviderStatus {
  const storage = normalizeKeyStorage(raw);
  return storage ? { ...status, key_storage: storage } : status;
}

export const CLOUD_STATUS_UNCONFIGURED: CloudProviderStatus = {
  configured: false,
  mode: "none",
  provider: "",
  model: "",
  detail: null,
};

export function normalizeCloudStatus(value: unknown, ok = true): CloudProviderStatus {
  if (!ok || !value || typeof value !== "object" || Array.isArray(value)) {
    return { ...CLOUD_STATUS_UNCONFIGURED };
  }
  const record = value as Record<string, unknown>;
  const rawMode = typeof record.mode === "string" ? record.mode : "none";
  const mode: CloudProviderMode =
    rawMode === "api_key" || rawMode === "cli_oauth" ? rawMode : "none";
  const configured = Boolean(record.configured) && mode !== "none";
  if (!configured) {
    return withKeyStorage({
      ...CLOUD_STATUS_UNCONFIGURED,
      detail: typeof record.detail === "string" && record.detail.trim()
        ? record.detail.trim()
        : null,
    }, record.key_storage);
  }
  return withKeyStorage({
    configured: true,
    mode,
    provider: typeof record.provider === "string" ? record.provider : "",
    model: typeof record.model === "string" ? record.model : "",
    detail: typeof record.detail === "string" && record.detail.trim()
      ? record.detail.trim()
      : null,
  }, record.key_storage);
}

export function cloudStatus() {
  return get<CloudProviderStatus>("/api/cloud/status", CLOUD_STATUS_UNCONFIGURED);
}

export function configureCloudProvider(input: CloudProviderConfigInput) {
  return post<CloudProviderStatus>("/api/cloud/config", input, CLOUD_STATUS_UNCONFIGURED);
}

export function clearCloudProvider() {
  return del<CloudProviderStatus>("/api/cloud/config", CLOUD_STATUS_UNCONFIGURED);
}
