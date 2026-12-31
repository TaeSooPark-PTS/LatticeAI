import { afterEach, describe, expect, it } from "vitest";
import { localModelsApi } from "./localModels";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";

afterEach(resetDispatcher);

describe("localModelsApi", () => {
  it("rescans local models with optional include_downloads flag", async () => {
    const calls = recordFetch(() => jsonResponse({
      status: "ok",
      local_models: [],
      local_discovery: { custom_dirs: [], include_downloads: true, scanned_roots: [], last_scanned_at: 1 },
      memory: { active_bytes: 0, total_bytes: 0, gpu_mem_gb: 0, gpu_mem_pct: 0, ram_gb: 0, available_ram_gb: null, loaded_model: null },
    }));

    const first = await localModelsApi.rescanLocalModels();
    const second = await localModelsApi.rescanLocalModels(true);

    expect(first.ok).toBe(true);
    expect(second.ok).toBe(true);
    expect(calls[0]!.method).toBe("POST");
    expect(calls[0]!.url.pathname).toBe("/models/local/rescan");
    expect(calls[0]!.body).toEqual({});
    expect(calls[1]!.body).toEqual({ include_downloads: true });
  });

  it("reads and updates local model discovery settings", async () => {
    const calls = recordFetch(() => jsonResponse({
      status: "ok",
      custom_dirs: ["/models"],
      include_downloads: false,
      env_dirs: [],
      effective_roots: [],
    }));

    const current = await localModelsApi.localModelSettings();
    const updated = await localModelsApi.updateLocalModelSettings({ add_dir: "/models", include_downloads: false });

    expect(current.ok).toBe(true);
    expect(updated.ok).toBe(true);
    expect(calls[0]!.method).toBe("GET");
    expect(calls[0]!.url.pathname).toBe("/models/local/settings");
    expect(calls[1]!.method).toBe("POST");
    expect(calls[1]!.url.pathname).toBe("/models/local/settings");
    expect(calls[1]!.body).toEqual({ add_dir: "/models", include_downloads: false });
  });

  it("loads a local model by path and unloads via POST /models/unload", async () => {
    const calls = recordFetch(() => jsonResponse({
      status: "ok",
      is_loaded: true,
      loaded: ["local:qwen"],
      current: "local:qwen",
    }));

    await localModelsApi.loadLocalModel("local:qwen");
    await localModelsApi.loadLocalModel("local:qwen", "llamacpp", "/models/qwen.gguf");
    await localModelsApi.unloadLocalModel("local:qwen");

    expect(calls[0]!.method).toBe("POST");
    expect(calls[0]!.url.pathname).toBe("/models/load");
    expect(calls[0]!.body).toEqual({ model_id: "local:qwen", engine: null, allow_download: false });
    expect(calls[1]!.body).toEqual({
      model_id: "local:qwen",
      engine: "llamacpp",
      path: "/models/qwen.gguf",
      allow_download: false,
    });
    expect(calls[2]!.method).toBe("POST");
    expect(calls[2]!.url.pathname).toBe("/models/unload");
    expect(calls[2]!.body).toEqual({ model_id: "local:qwen" });
  });
});
