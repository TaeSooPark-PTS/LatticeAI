import { afterEach, describe, expect, it } from "vitest";

import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import {
  CLOUD_STATUS_UNCONFIGURED,
  clearCloudProvider,
  cloudStatus,
  configureCloudProvider,
  normalizeCloudStatus,
  normalizeKeyStorage,
} from "./cloud";

describe("normalizeCloudStatus", () => {
  it("treats a failed read as not configured, never as a live provider", () => {
    expect(normalizeCloudStatus({ configured: true, mode: "api_key", provider: "x", model: "y" }, false))
      .toEqual(CLOUD_STATUS_UNCONFIGURED);
    expect(normalizeCloudStatus(undefined, false)).toEqual(CLOUD_STATUS_UNCONFIGURED);
    expect(normalizeCloudStatus(null, true)).toEqual(CLOUD_STATUS_UNCONFIGURED);
    expect(normalizeCloudStatus(["api_key"], true)).toEqual(CLOUD_STATUS_UNCONFIGURED);
  });

  it("treats mode none or an unknown mode as not configured even when configured is true", () => {
    expect(normalizeCloudStatus({ configured: true, mode: "none", provider: "x", model: "y" }))
      .toMatchObject({ configured: false, mode: "none", provider: "", model: "" });
    expect(normalizeCloudStatus({ configured: true, mode: "mystery", provider: "x", model: "y" }))
      .toMatchObject({ configured: false, mode: "none" });
    expect(normalizeCloudStatus({ configured: false, mode: "api_key", provider: "x", model: "y" }))
      .toMatchObject({ configured: false, mode: "none" });
    expect(normalizeCloudStatus({ configured: true, mode: 7, provider: "x" }))
      .toMatchObject({ configured: false, mode: "none" });
  });

  it("keeps an honest detail on the not-configured path", () => {
    expect(normalizeCloudStatus({ configured: false, mode: "none", detail: "  no key  " }))
      .toMatchObject({ configured: false, detail: "no key" });
    expect(normalizeCloudStatus({ configured: false, mode: "none", detail: "   " }))
      .toMatchObject({ configured: false, detail: null });
  });

  it("accepts an api_key or cli_oauth payload with optional identity fields", () => {
    expect(normalizeCloudStatus({
      configured: true, mode: "api_key", provider: "openai", model: "gpt-4o", detail: "live",
    })).toEqual({
      configured: true, mode: "api_key", provider: "openai", model: "gpt-4o", detail: "live",
    });
    expect(normalizeCloudStatus({
      configured: true, mode: "cli_oauth", provider: "Antigravity", model: "gemini-3.7-flash",
    })).toEqual({
      configured: true, mode: "cli_oauth", provider: "Antigravity", model: "gemini-3.7-flash", detail: null,
    });
    expect(normalizeCloudStatus({ configured: true, mode: "api_key" })).toEqual({
      configured: true, mode: "api_key", provider: "", model: "", detail: null,
    });
  });
});

describe("cloudStatus", () => {
  afterEach(resetDispatcher);

  it("reads GET /api/cloud/status and keeps a 404 as the unconfigured shape", async () => {
    const calls = recordFetch(() => jsonResponse({ detail: "missing" }, 404));
    const result = await cloudStatus();
    expect(calls[0]!.method).toBe("GET");
    expect(calls[0]!.url.pathname).toBe("/api/cloud/status");
    expect(result.ok).toBe(false);
    expect(result.status).toBe(404);
    expect(result.data).toEqual(CLOUD_STATUS_UNCONFIGURED);
  });

  it("posts POST /api/cloud/config and deletes DELETE /api/cloud/config", async () => {
    const calls = recordFetch(() => jsonResponse({ configured: true, mode: "api_key", provider: "openai", model: "gpt-4o-mini" }));
    const saved = await configureCloudProvider({ mode: "api_key", provider: "openai", api_key: "sk-1" });
    expect(calls[0]!.method).toBe("POST");
    expect(calls[0]!.url.pathname).toBe("/api/cloud/config");
    expect(saved.ok).toBe(true);

    const cleared = await clearCloudProvider();
    expect(calls[1]!.method).toBe("DELETE");
    expect(calls[1]!.url.pathname).toBe("/api/cloud/config");
    expect(cleared.ok).toBe(true);
  });
});

describe("normalizeKeyStorage", () => {
  it("keeps the storage location and cleanup state without secrets", () => {
    const status = normalizeCloudStatus({
      configured: true,
      mode: "api_key",
      provider: "openai",
      model: "gpt-4o-mini",
      key_storage: {
        location: "file",
        keychain_available: false,
        file_permissions: "0600",
        cleanup: { state: "pending", pending: 2, last_error: "keychain delete failed for sk-live-secret-123" },
      },
    });
    expect(status.key_storage).toEqual({
      location: "file",
      keychain_available: false,
      file_permissions: "0600",
      cleanup: { state: "pending", pending: 2, last_error: "keychain delete failed for [redacted]" },
    });
    expect(JSON.stringify(status)).not.toContain("sk-live-secret-123");
  });

  it("surfaces pending cleanup even when no provider is configured", () => {
    const status = normalizeCloudStatus({
      configured: false,
      mode: "none",
      key_storage: { location: "none", keychain_available: true, cleanup: { state: "pending", pending: 1 } },
    });
    expect(status.configured).toBe(false);
    expect(status.key_storage?.cleanup).toEqual({ state: "pending", pending: 1, last_error: null });
  });

  it("drops malformed storage payloads", () => {
    expect(normalizeKeyStorage({ location: "file" })?.cleanup.pending).toBe(0);
    expect(normalizeKeyStorage({ location: "none", cleanup: [] })?.cleanup.pending).toBe(0);
    expect(normalizeKeyStorage(null)).toBeUndefined();
    expect(normalizeKeyStorage({ location: "cloud" })).toBeUndefined();
    expect(normalizeKeyStorage({ location: "keychain", cleanup: { pending: -3 } })).toEqual({
      location: "keychain",
      keychain_available: false,
      file_permissions: null,
      cleanup: { state: "clean", pending: 0, last_error: null },
    });
  });
});
