import { afterEach, describe, expect, it, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";

import {
  extractActionableError,
  formatBytesCompact,
  localizeActionableBody,
  localizeActionableStep,
  pickLocalizedText,
  type ActionableError,
  type SetupJob,
} from "@/api/actionable";
import {
  ActionableErrorDialog,
  ActionableErrorHost,
  UnavailableModelDialog,
  navigateActionTarget,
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
  vi.restoreAllMocks();
});

describe("actionable helpers", () => {
  it("extracts valid payloads, normalizes optional fields, and rejects invalid ones", () => {
    expect(extractActionableError(null)).toBeNull();
    expect(extractActionableError("oops")).toBeNull();
    expect(extractActionableError({ code: "unknown", action: "retry" })).toBeNull();
    expect(extractActionableError({ code: "internal", action: "unknown" })).toBeNull();

    const minimal = extractActionableError({
      code: "internal",
      action: "retry",
      recommended_models: "not-array",
      remediation_steps: "not-array",
      retryable: 1,
    });
    expect(minimal).toEqual({
      code: "internal",
      action: "retry",
      message: "",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: null,
      detail: undefined,
      error: undefined,
    });

    const full = extractActionableError({
      code: "backend_offline",
      action: "reconnect_backend",
      message: "offline",
      remediation_steps: ["start"],
      recommended_models: [],
      retryable: false,
      action_target: "/host/health",
      detail: "refused",
      error: "backend_offline",
    });
    expect(full?.action_target).toBe("/host/health");
    expect(full?.detail).toBe("refused");
    expect(full?.error).toBe("backend_offline");
    expect(localizeActionableStep(captionUnavailableError(), "en")).toBeNull();
  });

  it("reads a fit refusal nested under detail and prefers its localized explanation", () => {
    const refusal = {
      detail: {
        code: "model_too_large",
        action: "change_request",
        message: "too large",
        remediation_steps: [],
        recommended_models: [
          { id: "small", name: "Small", size_hint: "min 8 GiB RAM", kind: "local_llm", size_bytes: 0, license: "" },
        ],
        retryable: false,
        capability: "model_fit",
        explanation: { key: "fit.refused.too_large", en: "Needs about 40.0 GiB", ko: "약 40.0 GiB가 필요합니다" },
      },
    };
    const parsed = extractActionableError(refusal);
    expect(parsed?.code).toBe("model_too_large");
    expect(parsed?.recommended_models[0]?.name).toBe("Small");
    expect(parsed?.explanation?.key).toBe("fit.refused.too_large");
    expect(localizeActionableBody(parsed!, "ko")).toBe("약 40.0 GiB가 필요합니다");
    expect(localizeActionableBody(parsed!, "en")).toBe("Needs about 40.0 GiB");
    expect(extractActionableError({ detail: { code: "nope", action: "retry" } })).toBeNull();
    expect(pickLocalizedText({ en: "only english" }, "en")).toBeNull();
    expect(pickLocalizedText({ en: "  ", ko: "가" }, "en")).toBeNull();
    expect(pickLocalizedText(null, "ko")).toBeNull();
  });

  it("formats byte counts compactly and navigates action targets", () => {
    expect(formatBytesCompact(0)).toBe("0 B");
    expect(formatBytesCompact(Number.NaN)).toBe("0 B");
    expect(formatBytesCompact(512)).toBe("512 B");
    expect(formatBytesCompact(2048)).toBe("2.0 KB");
    expect(formatBytesCompact(3 * 1024 * 1024)).toBe("3.0 MB");

    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    navigateActionTarget("#/system");
    expect(window.location.hash).toBe("#/system");
    navigateActionTarget("/review");
    expect(window.location.hash).toBe("#/review");
    navigateActionTarget("x-apple.systempreferences:privacy");
    expect(openSpy).toHaveBeenCalledWith(
      "x-apple.systempreferences:privacy",
      "_blank",
      "noopener,noreferrer",
    );
  });
});

describe("ActionableErrorDialog", () => {
  it("never displays raw HTTP status, stack traces, or internal codes and localizes ko/en", () => {
    const error = captionUnavailableError();
    const onClose = vi.fn();
    const { rerender } = render(
      <ActionableErrorDialog error={error} language="ko" onClose={onClose} />,
    );
    const dialog = screen.getByTestId("actionable-error-dialog");
    expect(dialog.textContent).toContain("이미지 설명 모델이 필요합니다");
    expect(dialog.textContent).toContain("ViT-GPT2 Captioning (INT8)");
    expect(dialog.textContent).toContain("~240 MB");
    expect(dialog.textContent).not.toContain("503");
    expect(dialog.textContent).not.toContain("onnx.rs");
    expect(dialog.textContent).not.toContain("caption_model_unavailable");

    const secondRadio = screen.getByTestId("actionable-model-blip-base-captioning-q8").querySelector("input")!;
    fireEvent.click(secondRadio);
    expect(secondRadio.checked).toBe(true);

    fireEvent.mouseDown(screen.getByTestId("actionable-error-dialog"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.mouseDown(screen.getByTestId("actionable-error-backdrop"));
    expect(onClose).toHaveBeenCalledTimes(1);

    rerender(<ActionableErrorDialog error={error} language="en" onClose={onClose} />);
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
        job: makeJob({ phase: "verifying", percent: 85, bytes_done: 250_000_000, file: null }),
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
    fireEvent.mouseDown(screen.getByTestId("actionable-error-backdrop"));
    expect(onClose).not.toHaveBeenCalled();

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

  it("handles immediate completion, synchronous setup response, and retry errors", async () => {
    const onClose = vi.fn();
    recordFetch(() =>
      jsonResponse({
        attached: false,
        job: makeJob({ phase: "done", percent: 100, bytes_total: 0, finished: true }),
      }, 202),
    );
    const { rerender } = render(
      <ActionableErrorDialog error={captionUnavailableError()} language="en" onClose={onClose} />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));

    const failingRetry = vi.fn().mockRejectedValue(new Error("boom"));
    recordFetch(() => jsonResponse({ ok: true, activated: true, model: {}, retrieval_models: {} }));
    rerender(
      <ActionableErrorDialog
        error={{ ...captionUnavailableError(), code: "vision_model_unavailable", action: "install_vision_model" }}
        language="en"
        onRetry={failingRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    expect((await screen.findByTestId("actionable-error-notice")).textContent).toContain(
      "An unexpected problem interrupted this request.",
    );
  });

  it("handles setup request failures (actionable and generic) and missing poll jobs", async () => {
    recordFetch(() =>
      jsonResponse(
        {
          code: "admin_required",
          action: "sign_in_as_admin",
          message: "admin",
          remediation_steps: [],
          recommended_models: [],
          retryable: false,
        },
        403,
      ),
    );
    const { rerender } = render(
      <ActionableErrorDialog error={captionUnavailableError()} language="en" onClose={vi.fn()} />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    await waitFor(() => {
      expect(screen.getByTestId("actionable-error-title").textContent).toBe(
        "Administrator access required",
      );
    });

    recordFetch(() => jsonResponse({ error: "boom" }, 500));
    rerender(
      <ActionableErrorDialog
        error={{ ...captionUnavailableError(), code: "image_gen_model_unavailable", action: "install_image_gen_model" }}
        language="en"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    expect((await screen.findByTestId("actionable-error-notice")).textContent).toContain(
      "The download was interrupted",
    );

    const pollReplies = [
      jsonResponse({ attached: false, job: makeJob({ phase: "downloading", percent: 10 }) }, 202),
      jsonResponse({ error: "gone" }, 404),
    ];
    recordFetch(() => pollReplies.shift()!);
    rerender(
      <ActionableErrorDialog
        error={{ ...captionUnavailableError(), code: "embedding_model_unavailable", action: "install_embedding_model" }}
        language="en"
        pollIntervalMs={10}
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    expect((await screen.findByTestId("actionable-error-notice")).textContent).toContain(
      "The download was interrupted",
    );
  });

  it("supports cancelling an active download inside the dialog (with and without error payload)", async () => {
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
            error: null,
          }),
        });
      }
      return jsonResponse({ job: makeJob({ phase: "downloading", percent: 25 }) });
    });

    const { rerender } = render(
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

    const failReplies = [
      jsonResponse({ attached: false, job: makeJob({ phase: "downloading", percent: 50 }) }, 202),
      jsonResponse({ job: makeJob({ phase: "failed", finished: true, error: null }) }),
    ];
    recordFetch(() => failReplies.shift()!);
    rerender(
      <ActionableErrorDialog
        error={{ ...captionUnavailableError(), code: "reranker_model_unavailable", action: "install_reranker_model" }}
        language="en"
        pollIntervalMs={10}
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-download-button"));
    await waitFor(() => {
      expect(screen.getByTestId("actionable-error-title").textContent).toBe(
        "Model download did not finish",
      );
    });
  });

  it("keeps polling if cancel response is not yet finished and surfaces SHA-256 failure cleanly", async () => {
    const replies = [
      jsonResponse({ attached: false, job: makeJob({ phase: "verifying", percent: 90 }) }, 202),
      jsonResponse({ error: "busy" }, 500),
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
        pollIntervalMs={30}
        onRetry={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId("actionable-download-button"));
    fireEvent.click(await screen.findByTestId("actionable-cancel-button"));

    await waitFor(() => {
      expect(screen.getByTestId("actionable-error-title").textContent).toBe(
        "SHA-256 verification failed",
      );
    });
    expect(screen.getByTestId("actionable-error-dialog").textContent).not.toContain("deadbeef");
  });

  it("handles non-model remediation: permissions, reconnect, kill switch, policy, disk space, and failure notices", async () => {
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
      action_target: null,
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
    expect(onOpenSettings).toHaveBeenCalledWith(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    );
    expect(screen.getByTestId("actionable-error-notice").textContent).toContain(
      "Opened permission settings",
    );

    rerender(<ActionableErrorDialog error={tccError} language="en" onClose={onClose} />);
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    expect(openSpy).toHaveBeenCalled();

    const offlineError: ActionableError = {
      code: "backend_offline",
      action: "reconnect_backend",
      message: "offline",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: "/host/health",
    };
    recordFetch(() => jsonResponse({ error: "down" }, 503));
    rerender(
      <ActionableErrorDialog
        error={offlineError}
        language="en"
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    expect((await screen.findByTestId("actionable-error-notice")).textContent).toContain(
      "still not responding",
    );

    recordFetch(() => jsonResponse({ status: "ok" }));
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
    recordFetch(() => jsonResponse({ error: "forbidden" }, 403));
    rerender(
      <ActionableErrorDialog
        error={killError}
        language="en"
        onRetry={onRetry}
        onClose={onClose}
      />,
    );
    fireEvent.click(screen.getByTestId("actionable-primary-button"));
    expect((await screen.findByTestId("actionable-error-notice")).textContent).toContain(
      "kill switch is engaged",
    );

    const killCalls = recordFetch(() =>
      jsonResponse({ kill_switch: { engaged: false, engagements: 1, reason: null } }),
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
      action_target: null,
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

    const installNoModels: ActionableError = {
      ...captionUnavailableError(),
      recommended_models: [],
    };
    rerender(
      <ActionableErrorDialog error={installNoModels} language="en" onClose={onClose} />,
    );
    expect(screen.queryByTestId("actionable-download-button")).toBeNull();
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
