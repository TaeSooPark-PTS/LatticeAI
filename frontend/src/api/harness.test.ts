import { afterEach, describe, expect, it, vi } from "vitest";
import { harnessApi, streamHarnessRun } from "./harness";
import { failFetchWith, jsonResponse, recordFetch, resetDispatcher, sseResponse } from "@/test/apiClientHarness";

afterEach(resetDispatcher);

describe("streamHarnessRun", () => {
  it("delivers trajectory records and the outcome frame and ignores the done marker", async () => {
    const calls = recordFetch(() => sseResponse([
      'event: trajectory\ndata: {"run_id":"r","sequence":0,"at_ms":1,"event":{"event":"run_started"}}\n\n',
      'event: outcome\ndata: {"outcome":{"run_id":"r","status":"succeeded","answer":"ok","steps":1},"loop":{"llm_calls":1}}\n\n',
      "event: other\ndata: {}\n\n",
      "data: [DONE]\n\n",
    ]));
    const onRecord = vi.fn();
    const onOutcome = vi.fn();
    const result = await streamHarnessRun({ task: "go" }, { onRecord, onOutcome });
    expect(result).toEqual({ ok: true, status: 200 });
    expect(onRecord).toHaveBeenCalledWith(expect.objectContaining({ sequence: 0 }));
    expect(onOutcome).toHaveBeenCalledWith(expect.objectContaining({ loop: { llm_calls: 1 } }));
    expect(calls[0]!.url.pathname).toBe("/harness/run");
    expect(calls[0]!.body).toEqual({ task: "go" });
    expect(await streamHarnessRun({ task: "go" })).toEqual({ ok: true, status: 200 });
  });

  it("reports refusals and unreadable error bodies", async () => {
    const replies = [
      jsonResponse({ detail: "busy" }, 409),
      jsonResponse({ error: "no_model_backend" }, 503),
      new Response("not json", { status: 404 }),
    ];
    recordFetch(() => replies.shift()!);
    expect(await streamHarnessRun({ task: "x" })).toEqual({ ok: false, status: 409, error: "busy" });
    expect(await streamHarnessRun({ task: "x" })).toEqual({ ok: false, status: 503, error: "no_model_backend" });
    expect(await streamHarnessRun({ task: "x" })).toEqual({ ok: false, status: 404, error: "404" });
  });

  it("extracts structured ActionableError payloads from failed harness runs", async () => {
    const actionable = {
      code: "kill_switch_engaged",
      action: "release_kill_switch",
      message: "stopped",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: "/harness/kill",
    };
    recordFetch(() => jsonResponse(actionable, 409));
    const result = await streamHarnessRun({ task: "x" });
    expect(result.ok).toBe(false);
    expect(result.status).toBe(409);
    expect(result.actionable?.code).toBe("kill_switch_engaged");
  });

  it("reports a network failure", async () => {
    failFetchWith(new Error("boom"));
    const failed = await streamHarnessRun({ task: "x" });
    expect(failed.ok).toBe(false);
    expect(failed.status).toBe(0);
  });
});

describe("harnessApi", () => {
  it("reads status and toggles the kill switch with or without a reason", async () => {
    const calls = recordFetch(() => jsonResponse({ kill_switch: { engaged: true, reason: null, engagements: 1 } }));
    expect((await harnessApi.harnessKill(true, "stop")).ok).toBe(true);
    expect((await harnessApi.harnessKill(false)).ok).toBe(true);
    expect((await harnessApi.harnessStatus()).ok).toBe(true);
    expect(calls.map((call) => call.body)).toEqual([{ engage: true, reason: "stop" }, { engage: false }, undefined]);
    expect(calls[2]!.url.pathname).toBe("/harness/status");
  });

  it("indexes, searches and removes images through the native vision routes", async () => {
    const replies = [
      jsonResponse({ available: true, vision: { backend: "onnx", state: "ready" }, indexed: 0, stale: 0 }),
      jsonResponse({ ok: true, model_id: "onnx-vision:m:3", indexed: [], total: 1 }),
      jsonResponse({ mode: "text", model_id: "onnx-vision:m:3", hits: [], stale: 0 }),
      jsonResponse({ ok: true, removed: 1 }),
      jsonResponse({ error: "vision_model_unavailable", detail: "none installed" }, 503),
    ];
    const calls = recordFetch(() => replies.shift()!);
    expect((await harnessApi.imageSearchStatus()).ok).toBe(true);
    expect((await harnessApi.indexImages([{ source: "a.png", data: "AAAA" }])).ok).toBe(true);
    expect((await harnessApi.searchImages({ query: "red", top_k: 3 })).ok).toBe(true);
    expect((await harnessApi.removeImage("abc")).ok).toBe(true);
    expect((await harnessApi.searchImages({ query: "red" })).ok).toBe(false);
    expect(calls.map((call) => call.url.pathname)).toEqual([
      "/harness/images/status",
      "/harness/images/index",
      "/harness/images/search",
      "/harness/images/remove",
      "/harness/images/search",
    ]);
    expect(calls.map((call) => call.body)).toEqual([
      undefined,
      { images: [{ source: "a.png", data: "AAAA" }] },
      { query: "red", top_k: 3 },
      { id: "abc" },
      { query: "red" },
    ]);
  });

  it("calls caption, image generation, modalities, and model setup endpoints with actionable errors", async () => {
    const actionableBody = {
      code: "caption_model_unavailable",
      action: "install_caption_model",
      message: "An image-to-text model is needed.",
      remediation_steps: ["Choose a recommended model."],
      recommended_models: [
        { id: "vit-gpt2-image-captioning-q8", name: "ViT-GPT2", size_hint: "~240 MB", kind: "caption" },
      ],
      retryable: true,
      action_target: "/harness/models/setup",
    };
    const replies = [
      jsonResponse({ available: false, modality: "image_caption", state: "not_installed", recommended_models: [] }),
      jsonResponse(actionableBody, 503),
      jsonResponse({ available: false, modality: "image_generation", state: "not_installed", recommended_models: [] }),
      jsonResponse({ image: "data:image/png;base64,AA==", model_id: "sd-turbo", provider: "onnx", seed: 1, steps: 2, width: 256, height: 256, latency_ms: 10, verdict: "pass" }),
      jsonResponse({ modalities: [], search_independent: true }),
      jsonResponse({ models: [] }),
      jsonResponse({ models: [] }),
      jsonResponse({ attached: false, job: { name: "vit-gpt2-image-captioning-q8", kind: "caption", phase: "queued", bytes_done: 0, bytes_total: 10, percent: 0, started_ms: 1, finished: false, cancel_requested: false } }, 202),
      jsonResponse({ job: { name: "vit-gpt2-image-captioning-q8", kind: "caption", phase: "done", bytes_done: 10, bytes_total: 10, percent: 100, started_ms: 1, finished: true, cancel_requested: false } }),
      jsonResponse({ jobs: [] }),
      jsonResponse({ cancelled: true, job: null }),
    ];
    const calls = recordFetch(() => replies.shift()!);

    expect((await harnessApi.captionStatus()).ok).toBe(true);
    const failedCaption = await harnessApi.captionImage({ image: "AAAA" });
    expect(failedCaption.ok).toBe(false);
    expect(failedCaption.actionable?.code).toBe("caption_model_unavailable");
    expect((await harnessApi.generateStatus()).ok).toBe(true);
    expect((await harnessApi.generateImage({ prompt: "red sunset" })).ok).toBe(true);
    expect((await harnessApi.modalities()).ok).toBe(true);
    expect((await harnessApi.recommendedModels("caption")).ok).toBe(true);
    expect((await harnessApi.recommendedModels()).ok).toBe(true);
    expect((await harnessApi.setupModel({ recommended: "vit-gpt2-image-captioning-q8", background: true })).ok).toBe(true);
    expect((await harnessApi.setupProgress("vit-gpt2-image-captioning-q8")).ok).toBe(true);
    expect((await harnessApi.setupProgress()).ok).toBe(true);
    expect((await harnessApi.cancelModelSetup("vit-gpt2-image-captioning-q8")).ok).toBe(true);

    expect(calls.map((call) => call.url.pathname)).toEqual([
      "/harness/images/caption/status",
      "/harness/images/caption",
      "/harness/images/generate/status",
      "/harness/images/generate",
      "/harness/modalities",
      "/harness/models/recommended",
      "/harness/models/recommended",
      "/harness/models/setup",
      "/harness/models/setup/progress",
      "/harness/models/setup/progress",
      "/harness/models/setup/cancel",
    ]);
  });
});
