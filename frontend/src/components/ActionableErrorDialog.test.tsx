import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";

import type { ActionableError, SetupJob } from "@/api/actionable";
import {
  ActionableErrorDialog,
  ActionableErrorHost,
  UnavailableModelDialog,
} from "./ActionableErrorDialog";
import { showActionableError, useActionableErrorStore } from "@/store/actionableErrorStore";
import { useAppStore } from "@/store/appStore";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";

function captionUnavailableError(): ActionableError {
  return {
    code: "caption_model_unavailable",
    action: "install_caption_model",
    message: "raw server message",
    detail: "HTTP 503 internal stack trace at onnx.rs:42",
    remediation_steps: ["step 1"],
    recommended_models: [
      {
        id: "vit-gpt2-image-captioning-q8",
        name: "ViT-GPT2 Captioning (INT8)",
        size_hint: "~240 MB",
        kind: "caption",
        size_bytes: 251_658_240,
        license: "Apache-2.0",
      },
      {
        id: "blip-base-captioning-q8",
        name: "BLIP Base Captioning (INT8)",
        size_hint: "~450 MB",
        kind: "caption",
        size_bytes: 471_859_200,
        license: "BSD-3-Clause",
      },
    ],
    retryable: true,
    action_target: "/harness/models/setup",
  };
}

function makeJob(overrides: Partial<SetupJob>): SetupJob {
  return {
    name: "vit-gpt2-image-captioning-q8",
    kind: "caption",
    phase: "downloading",
    file: "encoder_model.onnx",
    bytes_done: 100_000_000,
    bytes_total: 250_000_000,
    percent: 40,
    started_ms: 1,
    finished: false,
    cancel_requested: false,
    error: null,
    result: null,
    ...overrides,
  };
}

afterEach(() => {
  resetDispatcher();
  useActionableErrorStore.getState().clear();
  useAppStore.getState().setLanguage("en");
});

describe("ActionableErrorDialog", () => {
  it("never displays raw HTTP status, stack traces, or internal codes and localizes ko/en", () => {
    const error = captionUnavailableError();
    const { rerender } = render(
      <ActionableErrorDialog error={error} language="ko" onClose={vi.fn()} />,
    );
    const dialog = screen.getByTestId("actionable-error-dialog");
    expect(dialog.textContent).toContain("이미지 설명 모델이 필요합니다");
    expect(dialog.textContent).toContain("ViT-GPT2 Captioning (INT8)");
    expect(dialog.textContent).toContain("~240 MB");
    expect(dialog.textContent).not.toContain("503");
    expect(dialog.textContent).not.toContain("onnx.rs");
    expect(dialog.textContent).not.toContain("caption_model_unavailable");

    rerender(<ActionableErrorDialog error={error} language="en" onClose={vi.fn()} />);
    expect(screen.getByTestId("actionable-error-title").textContent).toBe(
      "Image captioning model required",
    );
    expect(screen.getByTestId("actionable-download-button").textContent).toContain(
      "Download & Use",
    );
  });

  it("downloads with live progress, verifies SHA-256, installs, and auto-retries on success", async () => {
    const replies = [
      jsonResponse({
        attached: false,
        job: makeJob({ phase: "downloading", percent: 35, bytes_done: 87_500_000 }),
      }, 202),
      jsonResponse({
        job: makeJob({ phase: "verifying", percent: 85, bytes_done: 250_000_000 }),
      }),
      jsonResponse({
        job: makeJob({ phase: "done", percent: 100, bytes_done: 250_000_000, finished: true }),
      }),
    ];
    const calls = recordFetch(() => replies.shift()!);
    const onRetry = vi.fn().mockResolvedValue(undefined);
    const onClose = vi.fn();

    render(
      <ActionableErrorDialog
        error={captionUnavailableError()}
        language="en"
        pollIntervalMs={10}
        onRetry={onRetry}
        onClose={onClose}
      />,
    );

    fireEvent.click(screen.getByTestId("actionable-download-button"));

    await waitFor(() => {
      expect(screen.getByTestId("actionable-install-progress")).toBeTruthy();
    });

    await waitFor(() => {
      expect(onRetry).toHaveBeenCalledTimes(1);
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    expect(calls[0]!.url.pathname).toBe("/harness/models/setup");
    expect(calls[0]!.body).toEqual({
      recommended: "vit-gpt2-image-captioning-q8",
      background: true,
      activate: true,
    });
    expect(calls[1]!.url.pathname).toBe("/harness/models/setup/progress");
  });

  it("supports cancelling an active download inside the dialog", async () => {
    const calls = recordFetch((url) => {
      if (url.pathname === "/harness/models/setup") {
        return jsonResponse({ attached: false, job: makeJob({ phase: "downloading", percent: 20 }) }, 202);
      }
      if (url.pathname === "/harness/models/setup/cancel") {
        return jsonResponse({
          cancelled: true,
          job: makeJob({
            phase: "cancelled",
            finished: true,
            cancel_requested: true,
            error: {
              code: "download_cancelled",
              action: "retry",
              message: "cancelled",
              remediation_steps: [],
              recommended_models: [],
              retryable: true,
            },
          }),
        });
      }
      return jsonResponse({ job: makeJob({ phase: "downloading", percent: 25 }) });
    });

    render(
      <ActionableErrorDialog
        error={captionUnavailableError()}
        language="en"
        pollIntervalMs={500}
        onClose={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId("actionable-download-button"));
    const cancelButton = await screen.findByTestId("actionable-cancel-button");
    fireEvent.click(cancelButton);

    await waitFor(() => {
      expect(screen.getByTestId("actionable-error-title").textContent).toBe("Download cancelled");
    });
    expect(calls.some((call) => call.url.pathname === "/harness/models/setup/cancel")).toBe(true);
  });

  it("surfaces SHA-256 checksum failure cleanly without raw error dumps", async () => {
    const replies = [
      jsonResponse({ attached: false, job: makeJob({ phase: "verifying", percent: 90 }) }, 202),
      jsonResponse({
        job: makeJob({
          phase: "failed",
          finished: true,
          error: {
            code: "checksum_mismatch",
            action: "retry",
            message: "bad sha",
            detail: "sha256 mismatch expected deadbeef",
            remediation_steps: [],
            recommended_models: [],
            retryable: true,
          },
        }),
      }),
    ];
    recordFetch(() => replies.shift()!);

    render(
      <ActionableErrorDialog
        error={captionUnavailableError()}
        language="en"
        pollIntervalMs={10}
        onRetry={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId("actionable-download-button"));

    await waitFor(() => {
      expect(screen.getByTestId("actionable-error-title").textContent).toBe(
        "SHA-256 verification failed",
      );
    });
    expect(screen.getByTestId("actionable-error-dialog").textContent).not.toContain("deadbeef");
  });

  it("handles non-model remediation: permissions, reconnect, kill switch, policy, disk space", async () => {
    const onOpenSettings = vi.fn();
    const onRetry = vi.fn().mockResolvedValue(undefined);
    const onClose = vi.fn();

    const tccError: ActionableError = {
      code: "tcc_permission_denied",
      action: "open_permission_settings",
      message: "denied",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    };

    const { rerender } = render(
      <ActionableErrorDialog
        error={tccError}
        language="en"
        onOpenSettings={onOpenSettings}
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    expect(onOpenSettings).toHaveBeenCalledWith(tccError.action_target);
    expect(screen.getByTestId("actionable-error-notice").textContent).toContain(
      "Opened permission settings",
    );

    const offlineError: ActionableError = {
      code: "backend_offline",
      action: "reconnect_backend",
      message: "offline",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: "/host/health",
    };
    recordFetch(() => jsonResponse({ status: "ok" }));
    rerender(
      <ActionableErrorDialog
        error={offlineError}
        language="en"
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    await waitFor(() => {
      expect(onRetry).toHaveBeenCalledTimes(1);
    });

    const killError: ActionableError = {
      code: "kill_switch_engaged",
      action: "release_kill_switch",
      message: "engaged",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: "/harness/kill",
    };
    const killCalls = recordFetch(() =>
      jsonResponse({ kill_switch: { engaged: false, engagements: 1, reason: null } }),
    );
    rerender(
      <ActionableErrorDialog
        error={killError}
        language="en"
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    await waitFor(() => {
      expect(onRetry).toHaveBeenCalledTimes(2);
    });
    expect(killCalls[0]!.url.pathname).toBe("/harness/kill");
    expect(killCalls[0]!.body).toEqual({ engage: false });

    const policyError: ActionableError = {
      code: "policy_denied",
      action: "review_policy",
      message: "policy",
      remediation_steps: [],
      recommended_models: [],
      retryable: false,
      action_target: "#/system",
    };
    rerender(
      <ActionableErrorDialog
        error={policyError}
        language="en"
        onOpenSettings={onOpenSettings}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    expect(onOpenSettings).toHaveBeenCalledWith("#/system");

    const diskError: ActionableError = {
      code: "insufficient_disk_space",
      action: "free_disk_space",
      message: "disk",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: null,
    };
    rerender(
      <UnavailableModelDialog
        error={diskError}
        language="ko"
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    expect(screen.getByTestId("actionable-error-title").textContent).toBe("디스크 공간이 부족합니다");
    fireEvent.click(screen.getByTestId("actionable-retry-button"));
    await waitFor(() => {
      expect(onRetry).toHaveBeenCalledTimes(3);
    });
  });

  it("mounts via ActionableErrorHost and responds to showActionableError", async () => {
    render(<ActionableErrorHost />);
    expect(screen.queryByTestId("actionable-error-dialog")).toBeNull();
    act(() => {
      showActionableError(captionUnavailableError());
    });
    expect(await screen.findByTestId("actionable-error-dialog")).toBeTruthy();
    fireEvent.click(screen.getByTestId("actionable-close-button"));
    expect(screen.queryByTestId("actionable-error-dialog")).toBeNull();
  });
});
