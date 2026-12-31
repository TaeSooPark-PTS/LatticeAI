import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import "@/i18n/workspace";
import { localModelsApi, type DiscoveredLocalModel } from "@/api/localModels";
import { t } from "@/i18n";
import { fail, ok, renderPage } from "@/test/renderPage";
import { ModelsPanel } from "./ModelsPanel";
import { useLocalModels } from "./hooks/useLocalModels";
import {
  deriveLocalModelsView,
  formatByteSize,
  formatMemoryFootprint,
  localFitPresentation,
  localFormatLabelKey,
  localSourceLabelKey,
  matchesLocalModel,
} from "./libraryDomain";

const SAMPLE_MODELS: DiscoveredLocalModel[] = [
  {
    id: "local:qwen-gguf",
    display_name: "Qwen 2.5 7B Q4",
    format: "gguf",
    engine: "llamacpp",
    path: "/Users/dev/models/qwen2.5-7b-q4.gguf",
    source: "custom",
    size_bytes: 4_800_000_000,
    fit_status: "fits",
    is_loaded: true,
  },
  {
    id: "local:llama-mlx",
    display_name: "Llama 3.2 8B MLX",
    format: "mlx",
    engine: "local_mlx",
    path: "/Users/dev/.cache/huggingface/hub/llama-3.2",
    source: "hf_cache",
    size_bytes: 5_400_000_000,
    fit_status: "tight",
    is_loaded: false,
  },
  {
    id: "local:gemma-ollama",
    display_name: "",
    format: "ollama",
    engine: "ollama",
    path: "ollama://gemma3:27b",
    source: "ollama",
    size_bytes: 18_500_000_000,
    fit_status: "too_large",
    is_loaded: false,
  },
  {
    id: "local:managed-small",
    display_name: "Managed Tiny",
    format: "gguf",
    engine: "llamacpp",
    path: "/Users/dev/.ltcai/hf-models/tiny.gguf",
    source: "managed",
    size_bytes: 512 * 1024 * 1024,
    fit_status: "unknown",
    is_loaded: false,
  },
  {
    id: "local:lmstudio-model",
    display_name: "LM Studio Pick",
    format: "gguf",
    engine: "llamacpp",
    path: "/Users/dev/.lmstudio/models/pick.gguf",
    source: "lmstudio",
    size_bytes: 2_147_483_648,
    fit_status: "fits",
    is_loaded: false,
  },
  {
    id: "local:downloads-model",
    display_name: "Downloaded Model",
    format: "gguf",
    engine: "llamacpp",
    path: "/Users/dev/Downloads/dl.gguf",
    source: "downloads",
    size_bytes: 1_073_741_824,
    fit_status: "fits",
    is_loaded: false,
  },
];

function makeModelsPayload(overrides: Record<string, unknown> = {}) {
  return {
    catalog: [],
    loaded: ["local:qwen-gguf"],
    current: "local:qwen-gguf",
    local_models: SAMPLE_MODELS,
    local_discovery: {
      custom_dirs: ["/Users/dev/models"],
      include_downloads: false,
      scanned_roots: [{ path: "/Users/dev/models", source: "custom", exists: true }],
      last_scanned_at: 1700000000,
    },
    memory: {
      active_bytes: 4_831_838_208,
      total_bytes: 34_359_738_368,
      gpu_mem_gb: 4.5,
      gpu_mem_pct: 14,
      ram_gb: 32,
      available_ram_gb: 18,
      loaded_model: "local:qwen-gguf",
    },
    ...overrides,
  };
}

function renderModels(
  api: Record<string, unknown> = {},
  language: "en" | "ko" = "en",
  localApi: Partial<Record<keyof typeof localModelsApi, (...args: never[]) => unknown>> = {},
) {
  for (const key of Object.keys(localModelsApi) as Array<keyof typeof localModelsApi>) {
    const override = localApi[key];
    const spy = vi.spyOn(localModelsApi, key as never) as unknown as {
      mockImplementation: (fn: (...args: unknown[]) => unknown) => void;
    };
    spy.mockImplementation(
      override ? (override as (...args: unknown[]) => unknown) : () => Promise.resolve(ok({})),
    );
  }
  return renderPage(<ModelsPanel />, {
    language,
    mode: "advanced",
    api: {
      models: ok(makeModelsPayload()),
      modelRecommendations: ok({ profile: {}, recommendations: { models: [] } }),
      embeddingsStatus: ok({ state: "production" }),
      ...api,
    },
  });
}

describe("local models domain helpers", () => {
  it("formats byte sizes, sources, formats, fit badges, and memory footprints", () => {
    expect(formatByteSize(0)).toBe("0 B");
    expect(formatByteSize(-10)).toBe("0 B");
    expect(formatByteSize(Number.NaN)).toBe("0 B");
    expect(formatByteSize(100)).toBe("1 KB");
    expect(formatByteSize(1024 * 64)).toBe("64 KB");
    expect(formatByteSize(512 * 1024 * 1024)).toBe("512 MB");
    expect(formatByteSize(4 * 1024 ** 3)).toBe("4.0 GB");

    expect(localSourceLabelKey("managed")).toBe("library.local.source.managed");
    expect(localSourceLabelKey("hf_cache")).toBe("library.local.source.hf_cache");
    expect(localSourceLabelKey("downloads")).toBe("library.local.source.downloads");
    expect(localSourceLabelKey("lmstudio")).toBe("library.local.source.lmstudio");
    expect(localSourceLabelKey("ollama")).toBe("library.local.source.ollama");
    expect(localSourceLabelKey("custom")).toBe("library.local.source.custom");
    expect(localSourceLabelKey("other")).toBe("library.local.source.custom");

    expect(localFormatLabelKey("gguf")).toBe("library.local.format.gguf");
    expect(localFormatLabelKey("mlx")).toBe("library.local.format.mlx");
    expect(localFormatLabelKey("ollama")).toBe("library.local.format.ollama");
    expect(localFormatLabelKey("other")).toBe("library.local.format.gguf");

    expect(localFitPresentation("fits")).toEqual({ labelKey: "library.local.fit.fits", variant: "success" });
    expect(localFitPresentation("tight")).toEqual({ labelKey: "library.local.fit.tight", variant: "warning" });
    expect(localFitPresentation("too_large")).toEqual({ labelKey: "library.local.fit.too_large", variant: "danger" });
    expect(localFitPresentation("unknown")).toEqual({ labelKey: "library.local.fit.unknown", variant: "muted" });

    expect(formatMemoryFootprint({ active_bytes: 2 * 1024 ** 3, total_bytes: 16 * 1024 ** 3 }, "en")).toBe("2.0 GB / 16.0 GB");
    expect(formatMemoryFootprint({ used_bytes: 6 * 1024 ** 3, budget_bytes: 24 * 1024 ** 3 }, "en")).toBe("6.0 GB / 24.0 GB");
    expect(formatMemoryFootprint({ gpu_mem_gb: 3.25 }, "en")).toBe("3.3 GB");
    expect(formatMemoryFootprint({}, "ko")).toBe("0 B");
  });

  it("derives loaded display name from local_models, catalog, or humanized fallback", () => {
    const fromCatalog = deriveLocalModelsView({
      loaded: ["org/model-a"],
      models: [{}, { model_id: "org/model-a", name: "Catalog Name" }],
    });
    expect(fromCatalog.loadedDisplayName).toBe("Catalog Name");

    const fromCatalogId = deriveLocalModelsView({
      loaded: ["org/model-b"],
      catalog: [{ id: "org/model-b", name: "Catalog Id Name" }],
    });
    expect(fromCatalogId.loadedDisplayName).toBe("Catalog Id Name");

    const fromFallback = deriveLocalModelsView({
      current: "org/qwen-3-8b-4bit",
      local_models: [
        {
          id: "org/qwen-3-8b-4bit",
          display_name: "",
          format: "mlx",
          engine: "local_mlx",
          path: "/m",
          source: "hf_cache",
          size_bytes: 1000,
          fit_status: "fits",
          is_loaded: false,
        },
      ],
    });
    expect(fromFallback.loadedDisplayName).toBe("Qwen 3 8b");
    expect(fromFallback.localModels[0]!.is_loaded).toBe(true);

    const fromLocalOnly = deriveLocalModelsView({
      local_models: [
        {
          id: "local:only-loaded",
          display_name: "Only Loaded",
          format: "gguf",
          engine: "llamacpp",
          path: "/m.gguf",
          source: "custom",
          size_bytes: 1000,
          fit_status: "fits",
          is_loaded: true,
        },
      ],
    });
    expect(fromLocalOnly.loadedModelId).toBe("local:only-loaded");
    expect(fromLocalOnly.loadedDisplayName).toBe("Only Loaded");

    const fromMultiResident = deriveLocalModelsView({
      loaded: ["local:a", "local:b"],
      current: "local:b",
      local_models: [
        {
          id: "local:a",
          display_name: "Small A",
          format: "gguf",
          engine: "llamacpp",
          path: "/a.gguf",
          source: "custom",
          size_bytes: 2 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: true,
        },
        {
          id: "local:b",
          display_name: "Small B",
          format: "mlx",
          engine: "local_mlx",
          path: "/b",
          source: "hf_cache",
          size_bytes: 3 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: true,
        },
      ],
      memory: {
        used_bytes: 5 * 1024 ** 3,
        budget_bytes: 24 * 1024 ** 3,
        resident_models: [
          { model_id: "local:a", display_name: "Small A", engine: "llamacpp", memory_bytes: 2 * 1024 ** 3, last_used_at: 10 },
          { model_id: "local:b", display_name: "", engine: "local_mlx", memory_bytes: 3 * 1024 ** 3, last_used_at: 20 },
          { model_id: "", display_name: "Ignored Empty Id", engine: "llamacpp", memory_bytes: 0, last_used_at: 0 },
        ],
      },
    });
    expect(fromMultiResident.residentModels).toHaveLength(3);
    expect(fromMultiResident.residentModels[1]!.display_name).toBe("Small B");
    expect(fromMultiResident.budgetPercent).toBe(21);

    const idle = deriveLocalModelsView({});
    expect(idle.loadedModelId).toBe("");
    expect(idle.loadedDisplayName).toBe("");
    expect(idle.residentModels).toEqual([]);

    expect(matchesLocalModel({ id: "local:q", path: "/p/q.gguf" }, "")).toBe(false);
    expect(matchesLocalModel({ id: "local:q", path: "/p/q.gguf" }, "/p/q.gguf")).toBe(true);
    expect(matchesLocalModel({ id: "llamacpp:/p/q.gguf", path: "/p/q.gguf" }, "llamacpp:/p/q.gguf::global")).toBe(true);
    expect(matchesLocalModel({ id: "local_mlx:/p/small-a", path: "/p/small-a" }, "/p/small-a")).toBe(true);
  });

  it("normalizes ::global owner suffixes and bare MLX paths in loaded/current/evicted state", async () => {
    const modelsPayload = {
      catalog: [],
      loaded: ["llamacpp:/models/qwen.gguf::global", "/models/small-a", "ollama:llama3::global"],
      current: "llamacpp:/models/qwen.gguf::global",
      local_models: [
        {
          id: "llamacpp:/models/qwen.gguf",
          display_name: "Qwen GGUF",
          format: "gguf",
          engine: "llamacpp",
          path: "/models/qwen.gguf",
          source: "custom",
          size_bytes: 4 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: false,
        },
        {
          id: "local_mlx:/models/small-a",
          display_name: "Small A MLX",
          format: "mlx",
          engine: "local_mlx",
          path: "/models/small-a",
          source: "custom",
          size_bytes: 2 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: false,
        },
        {
          id: "ollama:llama3",
          display_name: "Llama 3 Ollama",
          format: "ollama",
          engine: "ollama",
          path: "ollama://llama3",
          source: "ollama",
          size_bytes: 3 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: false,
        },
        {
          id: "llamacpp:/models/next.gguf",
          display_name: "Next GGUF",
          format: "gguf",
          engine: "llamacpp",
          path: "/models/next.gguf",
          source: "custom",
          size_bytes: 5 * 1024 ** 3,
          fit_status: "fits",
          is_loaded: false,
        },
      ],
      local_discovery: {
        custom_dirs: ["/models"],
        include_downloads: false,
        scanned_roots: [],
        last_scanned_at: 1,
      },
      memory: {
        active_bytes: 9 * 1024 ** 3,
        total_bytes: 32 * 1024 ** 3,
        used_bytes: 9 * 1024 ** 3,
        budget_bytes: 24 * 1024 ** 3,
        gpu_mem_gb: 9,
        gpu_mem_pct: 38,
        ram_gb: 32,
        available_ram_gb: 15,
        loaded_model: "llamacpp:/models/qwen.gguf::global",
        resident_models: [
          { model_id: "llamacpp:/models/qwen.gguf::global", display_name: "", engine: "llamacpp", memory_bytes: 4 * 1024 ** 3, last_used_at: 10 },
          { model_id: "/models/small-a", display_name: "", engine: "local_mlx", memory_bytes: 2 * 1024 ** 3, last_used_at: 20 },
          { model_id: "ollama:llama3::global", display_name: "", engine: "ollama", memory_bytes: 3 * 1024 ** 3, last_used_at: 30 },
        ],
      },
    };

    let modelsCalls = 0;
    const models = vi.fn(() => {
      modelsCalls += 1;
      if (modelsCalls === 1) return Promise.resolve(ok(modelsPayload));
      return new Promise(() => {});
    });
    const loadLocalModel = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      is_loaded: true,
      current: "llamacpp:/models/next.gguf::global",
      loaded: ["llamacpp:/models/next.gguf::global", "/models/small-a"],
      evicted: ["llamacpp:/models/qwen.gguf::global", "ollama:llama3::global"],
      memory: {
        ...modelsPayload.memory,
        used_bytes: 7 * 1024 ** 3,
        loaded_model: "llamacpp:/models/next.gguf::global",
        resident_models: [
          { model_id: "llamacpp:/models/next.gguf::global", display_name: "Next GGUF", engine: "llamacpp", memory_bytes: 5 * 1024 ** 3, last_used_at: 40 },
          { model_id: "/models/small-a", display_name: "Small A MLX", engine: "local_mlx", memory_bytes: 2 * 1024 ** 3, last_used_at: 20 },
        ],
      },
    })));

    renderModels({ models }, "en", { loadLocalModel });
    await screen.findByTestId("local-models-list");

    expect(screen.getByTestId("local-model-action-llamacpp:/models/qwen.gguf").textContent).toContain("Unload");
    expect(screen.getByTestId("local-model-action-local_mlx:/models/small-a").textContent).toContain("Unload");
    expect(screen.getByTestId("local-model-action-ollama:llama3").textContent).toContain("Unload");
    expect(screen.getByTestId("local-model-action-llamacpp:/models/next.gguf").textContent).toContain("Load");
    expect(screen.getByTestId("local-models-resident-list").textContent).toContain("Qwen GGUF");
    expect(screen.getByTestId("local-models-resident-list").textContent).toContain("Small A MLX");
    expect(screen.getByTestId("local-models-resident-list").textContent).toContain("Llama 3 Ollama");

    await userEvent.click(screen.getByTestId("local-model-action-llamacpp:/models/next.gguf"));
    await waitFor(() => expect(screen.getByTestId("local-model-action-llamacpp:/models/next.gguf").textContent).toContain("Unload"));
    expect(screen.getByTestId("local-model-action-local_mlx:/models/small-a").textContent).toContain("Unload");
    expect(screen.getByTestId("local-model-action-llamacpp:/models/qwen.gguf").textContent).toContain("Load");
    expect(screen.getByTestId("local-model-action-ollama:llama3").textContent).toContain("Load");
    expect(screen.getByTestId("local-models-evicted-notice").textContent).toContain("Qwen GGUF");
    expect(screen.getByTestId("local-models-evicted-notice").textContent).toContain("Llama 3 Ollama");
  });
});

describe("LocalModelsSection inside ModelsPanel", () => {
  beforeEach(() => vi.restoreAllMocks());

  it("renders loaded model, active memory footprint, and all local model badges in EN and KO", async () => {
    const enView = renderModels({}, "en");
    await screen.findByTestId("local-models-list");

    expect(screen.getByTestId("local-models-active-name").textContent).toBe("Qwen 2.5 7B Q4");
    expect(screen.getByTestId("local-models-active-memory").textContent).toBe("4.5 GB / 32.0 GB");

    const qwenRow = screen.getByTestId("local-model-row-local:qwen-gguf");
    expect(qwenRow.textContent).toContain("Custom");
    expect(qwenRow.textContent).toContain("GGUF");
    expect(qwenRow.textContent).toContain("4.5 GB");
    expect(qwenRow.textContent).toContain("Fits");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Unload");

    const llamaRow = screen.getByTestId("local-model-row-local:llama-mlx");
    expect(llamaRow.textContent).toContain("HF Cache");
    expect(llamaRow.textContent).toContain("MLX");
    expect(llamaRow.textContent).toContain("Tight fit");
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Load");

    const ollamaRow = screen.getByTestId("local-model-row-local:gemma-ollama");
    expect(ollamaRow.textContent).toContain("Ollama");
    expect(ollamaRow.textContent).toContain("Too large");

    expect(screen.getByTestId("local-model-row-local:managed-small").textContent).toContain("Managed");
    expect(screen.getByTestId("local-model-row-local:managed-small").textContent).toContain("512 MB");
    expect(screen.getByTestId("local-model-row-local:managed-small").textContent).toContain("Unknown fit");
    expect(screen.getByTestId("local-model-row-local:lmstudio-model").textContent).toContain("LM Studio");
    expect(screen.getByTestId("local-model-row-local:downloads-model").textContent).toContain("Downloads");
    enView.unmount();

    renderModels({}, "ko");
    await screen.findByTestId("local-models-list");
    expect(screen.getByTestId("local-model-row-local:qwen-gguf").textContent).toContain(t("ko", "library.local.source.custom"));
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain(t("ko", "library.local.unload"));
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain(t("ko", "library.local.load"));
  });

  it("handles one-click Load and Unload with transition spinners and disabled controls", async () => {
    let resolveLoad!: (value: unknown) => void;
    const loadLocalModel = vi.fn(() => new Promise((resolve) => { resolveLoad = resolve; }));
    let resolveUnload!: (value: unknown) => void;
    const unloadLocalModel = vi.fn(() => new Promise((resolve) => { resolveUnload = resolve; }));

    const state = { payload: makeModelsPayload() };
    const models = vi.fn(() => Promise.resolve(ok(state.payload)));
    renderModels({ models }, "en", { loadLocalModel, unloadLocalModel });

    const loadBtn = await screen.findByTestId("local-model-action-local:llama-mlx");
    await userEvent.click(loadBtn);

    expect(loadLocalModel).toHaveBeenCalledWith(
      "local:llama-mlx",
      "local_mlx",
      "/Users/dev/.cache/huggingface/hub/llama-3.2",
    );
    expect(loadBtn.hasAttribute("disabled")).toBe(true);
    expect(loadBtn.textContent).toContain("Loading");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").hasAttribute("disabled")).toBe(true);

    const switchedMemory = {
      active_bytes: 5_400_000_000,
      total_bytes: 34_359_738_368,
      gpu_mem_gb: 5.0,
      gpu_mem_pct: 16,
      ram_gb: 32,
      available_ram_gb: 16,
      loaded_model: "local:llama-mlx",
    };
    state.payload = makeModelsPayload({
      loaded: ["local:llama-mlx"],
      current: "local:llama-mlx",
      local_models: SAMPLE_MODELS.map((m) => ({ ...m, is_loaded: m.id === "local:llama-mlx" })),
      memory: switchedMemory,
    });
    await act(async () => {
      resolveLoad(ok({
        status: "ok",
        is_loaded: true,
        current: "local:llama-mlx",
        loaded: ["local:llama-mlx"],
        memory: switchedMemory,
      }));
    });

    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("Llama 3.2 8B MLX"));

    const activeUnloadBtn = screen.getByTestId("local-models-resident-unload-local:llama-mlx");
    await userEvent.click(activeUnloadBtn);
    expect(unloadLocalModel).toHaveBeenCalledWith("local:llama-mlx");
    expect(activeUnloadBtn.textContent).toContain("Unloading");
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Unloading");

    const idleMemory = {
      active_bytes: 0,
      total_bytes: 34_359_738_368,
      gpu_mem_gb: 0,
      gpu_mem_pct: 0,
      ram_gb: 32,
      available_ram_gb: 24,
      loaded_model: null,
    };
    state.payload = makeModelsPayload({
      loaded: [],
      current: null,
      local_models: SAMPLE_MODELS.map((m) => ({ ...m, is_loaded: false })),
      memory: idleMemory,
    });
    await act(async () => {
      resolveUnload(ok({
        status: "ok",
        unloaded: "local:llama-mlx",
        process_released: true,
        is_loaded: false,
        loaded: [],
        current: null,
        memory: idleMemory,
      }));
    });

    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("No model loaded"));
    expect(screen.queryByTestId("local-models-resident-list")).toBeNull();
  });

  it("unloads directly from a loaded model row and handles fallback load payload", async () => {
    const unloadLocalModel = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      unloaded: "local:qwen-gguf",
      process_released: true,
      is_loaded: false,
      loaded: [],
      current: null,
      memory: { active_bytes: 0, total_bytes: 0, gpu_mem_gb: 0, gpu_mem_pct: 0, ram_gb: 0, available_ram_gb: null, loaded_model: null },
    })));
    const loadLocalModel = vi.fn(() => Promise.resolve(ok({})));
    const state = { payload: makeModelsPayload() };
    const models = vi.fn(() => Promise.resolve(ok(state.payload)));

    renderModels({ models }, "en", { unloadLocalModel, loadLocalModel });
    const rowUnload = await screen.findByTestId("local-model-action-local:qwen-gguf");
    await userEvent.click(rowUnload);
    await waitFor(() => expect(unloadLocalModel).toHaveBeenCalledWith("local:qwen-gguf"));

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(loadLocalModel).toHaveBeenCalledWith(
      "local:llama-mlx",
      "local_mlx",
      "/Users/dev/.cache/huggingface/hub/llama-3.2",
    ));
  });

  it("supports Rescan, ~/Downloads opt-in toggle (OFF by default), and Add/Browse/Remove custom folders", async () => {
    let resolveRescan!: (value: unknown) => void;
    const rescanLocalModels = vi.fn(() => new Promise((resolve) => { resolveRescan = resolve; }));
    const updateLocalModelSettings = vi.fn((patch: Record<string, unknown>) => {
      if (patch.include_downloads !== undefined) {
        state.payload = makeModelsPayload({
          local_discovery: {
            custom_dirs: state.dirs,
            include_downloads: Boolean(patch.include_downloads),
            scanned_roots: [],
            last_scanned_at: 2,
          },
        });
        return Promise.resolve(ok({
          status: "ok",
          custom_dirs: state.dirs,
          include_downloads: Boolean(patch.include_downloads),
          env_dirs: [],
          effective_roots: [],
        }));
      }
      if (typeof patch.add_dir === "string") {
        state.dirs = [...state.dirs, patch.add_dir];
      }
      if (typeof patch.remove_dir === "string") {
        state.dirs = state.dirs.filter((d) => d !== patch.remove_dir);
      }
      state.payload = makeModelsPayload({
        local_discovery: {
          custom_dirs: state.dirs,
          include_downloads: false,
          scanned_roots: [],
          last_scanned_at: 3,
        },
      });
      return Promise.resolve(ok({
        status: "ok",
        custom_dirs: state.dirs,
        include_downloads: false,
        env_dirs: [],
        effective_roots: [],
        local_models: SAMPLE_MODELS,
        local_discovery: {
          custom_dirs: state.dirs,
          include_downloads: false,
          scanned_roots: [],
          last_scanned_at: 3,
        },
      }));
    });
    const selectFolder = vi.fn()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce("/Volumes/External/gguf");

    const state = { dirs: ["/Users/dev/models"], payload: makeModelsPayload() };
    const models = vi.fn(() => Promise.resolve(ok(state.payload)));
    renderModels({ models, selectFolder }, "en", { rescanLocalModels, updateLocalModelSettings });

    const toggle = await screen.findByTestId("local-models-downloads-toggle");
    expect(toggle.getAttribute("aria-checked")).toBe("false");

    await userEvent.click(toggle);
    await waitFor(() => expect(updateLocalModelSettings).toHaveBeenCalledWith({ include_downloads: true }));
    await waitFor(() => expect(screen.getByTestId("local-models-downloads-toggle").getAttribute("aria-checked")).toBe("true"));

    const rescanBtn = screen.getByTestId("local-models-rescan");
    await userEvent.click(rescanBtn);
    expect(rescanLocalModels).toHaveBeenCalledWith(true);
    expect(rescanBtn.textContent).toContain("Scanning");
    await act(async () => {
      resolveRescan(ok({
        status: "ok",
        local_models: SAMPLE_MODELS,
        local_discovery: state.payload.local_discovery,
        memory: state.payload.memory,
      }));
    });
    await waitFor(() => expect(screen.getByTestId("local-models-rescan").textContent).toContain("Rescan"));

    const input = screen.getByTestId("local-models-folder-input") as HTMLInputElement;
    await userEvent.type(input, "/Users/dev/extra-models");
    await userEvent.click(screen.getByTestId("local-models-add-folder"));
    await waitFor(() => expect(updateLocalModelSettings).toHaveBeenCalledWith({ add_dir: "/Users/dev/extra-models" }));
    await waitFor(() => expect(input.value).toBe(""));
    expect(screen.getByTestId("local-models-custom-dirs").textContent).toContain("/Users/dev/extra-models");

    await userEvent.click(screen.getByTestId("local-models-browse-folder"));
    expect(selectFolder).toHaveBeenCalledTimes(1);
    await userEvent.click(screen.getByTestId("local-models-browse-folder"));
    await waitFor(() => expect(updateLocalModelSettings).toHaveBeenCalledWith({ add_dir: "/Volumes/External/gguf" }));

    await userEvent.click(screen.getByTestId("local-models-remove-dir-0"));
    await waitFor(() => expect(updateLocalModelSettings).toHaveBeenCalledWith({ remove_dir: "/Users/dev/models" }));
  });

  it("shows empty state, surfaces action errors, and toggles collapsible catalog recommendations", async () => {
    const rescanLocalModels = vi.fn()
      .mockResolvedValueOnce(fail("Permission denied", {}))
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} });
    const updateLocalModelSettings = vi.fn()
      .mockResolvedValueOnce(fail("Relative path not allowed", {}))
      .mockResolvedValueOnce({ ok: false, status: 400, source: "unavailable", data: {} });
    const loadLocalModel = vi.fn()
      .mockResolvedValueOnce(fail("Insufficient VRAM", {}))
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} });
    const unloadLocalModel = vi.fn()
      .mockResolvedValueOnce(fail("Worker busy", {}))
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} });

    const emptyView = renderModels({
      models: ok(makeModelsPayload({
        local_models: [],
        loaded: [],
        current: null,
        local_discovery: { custom_dirs: [], include_downloads: false, scanned_roots: [], last_scanned_at: 0 },
        memory: { active_bytes: 0, total_bytes: 0, gpu_mem_gb: 0, gpu_mem_pct: 0, ram_gb: 0, available_ram_gb: null, loaded_model: null },
      })),
    }, "en", {
      rescanLocalModels,
      updateLocalModelSettings,
    });

    expect(await screen.findByText("No local models detected")).toBeTruthy();
    expect(screen.queryByTestId("local-models-custom-dirs")).toBeNull();

    await userEvent.click(screen.getByTestId("local-models-rescan"));
    expect((await screen.findByTestId("local-models-error")).textContent).toBe("Permission denied");

    await userEvent.click(screen.getByTestId("local-models-rescan"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe(t("en", "library.local.actionFailed")));

    const input = screen.getByTestId("local-models-folder-input") as HTMLInputElement;
    await userEvent.type(input, "relative/dir");
    await userEvent.click(screen.getByTestId("local-models-add-folder"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe("Relative path not allowed"));
    expect(input.value).toBe("relative/dir");

    await userEvent.click(screen.getByTestId("local-models-downloads-toggle"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe(t("en", "library.local.actionFailed")));

    const collapseBtn = screen.getByTestId("library-catalog-toggle");
    expect(collapseBtn.getAttribute("aria-expanded")).toBe("true");
    await userEvent.click(collapseBtn);
    expect(collapseBtn.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("checkbox")).toBeNull();
    await userEvent.click(collapseBtn);
    expect(collapseBtn.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("checkbox")).toBeTruthy();
    emptyView.unmount();

    renderModels({}, "en", { loadLocalModel, unloadLocalModel });
    await screen.findByTestId("local-models-list");

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe("Insufficient VRAM"));

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe(t("en", "library.local.actionFailed")));

    await userEvent.click(screen.getByTestId("local-model-action-local:qwen-gguf"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe("Worker busy"));

    await userEvent.click(screen.getByTestId("local-model-action-local:qwen-gguf"));
    await waitFor(() => expect(screen.getByTestId("local-models-error").textContent).toBe(t("en", "library.local.actionFailed")));
  });

  it("immediately syncs cached local_models is_loaded on A->B switch and unload before refetch completes", async () => {
    let modelsCalls = 0;
    const models = vi.fn(() => {
      modelsCalls += 1;
      if (modelsCalls === 1) return Promise.resolve(ok(makeModelsPayload()));
      return new Promise(() => {});
    });
    const loadLocalModel = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      is_loaded: true,
      current: "local:llama-mlx",
      loaded: ["local:llama-mlx"],
      memory: {
        active_bytes: 5_368_709_120,
        total_bytes: 34_359_738_368,
        gpu_mem_gb: 5.0,
        gpu_mem_pct: 16,
        ram_gb: 32,
        available_ram_gb: 16,
        loaded_model: "local:llama-mlx",
      },
    })));
    const unloadLocalModel = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      unloaded: "local:llama-mlx",
      process_released: true,
      is_loaded: false,
      loaded: [],
      current: null,
      memory: {
        active_bytes: 0,
        total_bytes: 34_359_738_368,
        gpu_mem_gb: 0,
        gpu_mem_pct: 0,
        ram_gb: 32,
        available_ram_gb: 24,
        loaded_model: null,
      },
    })));

    renderModels({ models }, "en", { loadLocalModel, unloadLocalModel });
    await screen.findByTestId("local-models-list");
    expect(screen.getByTestId("local-models-active-name").textContent).toBe("Qwen 2.5 7B Q4");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Unload");

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("Llama 3.2 8B MLX"));
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Load");
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Unload");

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("No model loaded"));
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Load");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Load");
    expect(screen.queryByTestId("local-models-resident-list")).toBeNull();
  });

  it("supports simultaneous multi-model residency, per-model memory shares, selective unload, and LRU auto-eviction", async () => {
    let modelsCalls = 0;
    const models = vi.fn(() => {
      modelsCalls += 1;
      if (modelsCalls === 1) {
        return Promise.resolve(ok(makeModelsPayload({
          memory: {
            active_bytes: 4 * 1024 ** 3,
            total_bytes: 32 * 1024 ** 3,
            used_bytes: 4 * 1024 ** 3,
            budget_bytes: 24 * 1024 ** 3,
            gpu_mem_gb: 4.0,
            gpu_mem_pct: 17,
            ram_gb: 32,
            available_ram_gb: 20,
            loaded_model: "local:qwen-gguf",
            resident_models: [
              {
                model_id: "local:qwen-gguf",
                display_name: "Qwen 2.5 7B Q4",
                engine: "llamacpp",
                memory_bytes: 4 * 1024 ** 3,
                last_used_at: 100,
              },
            ],
          },
        })));
      }
      return new Promise(() => {});
    });

    const loadLocalModel = vi.fn()
      .mockResolvedValueOnce(ok({
        status: "ok",
        is_loaded: true,
        current: "local:llama-mlx",
        evicted: [],
        memory: {
          active_bytes: 9 * 1024 ** 3,
          total_bytes: 32 * 1024 ** 3,
          used_bytes: 9 * 1024 ** 3,
          budget_bytes: 24 * 1024 ** 3,
          gpu_mem_gb: 9.0,
          gpu_mem_pct: 38,
          ram_gb: 32,
          available_ram_gb: 15,
          loaded_model: "local:llama-mlx",
          resident_models: [
            {
              model_id: "local:qwen-gguf",
              display_name: "Qwen 2.5 7B Q4",
              engine: "llamacpp",
              memory_bytes: 4 * 1024 ** 3,
              last_used_at: 100,
            },
            {
              model_id: "local:llama-mlx",
              display_name: "Llama 3.2 8B MLX",
              engine: "local_mlx",
              memory_bytes: 5 * 1024 ** 3,
              last_used_at: 200,
            },
          ],
        },
      }))
      .mockResolvedValueOnce(ok({
        status: "ok",
        is_loaded: true,
        current: "local:lmstudio-model",
        loaded: ["local:lmstudio-model"],
        evicted: ["local:llama-mlx", "org/unlisted-evicted"],
        memory: {
          active_bytes: 2 * 1024 ** 3,
          total_bytes: 32 * 1024 ** 3,
          used_bytes: 2 * 1024 ** 3,
          budget_bytes: 24 * 1024 ** 3,
          gpu_mem_gb: 2.0,
          gpu_mem_pct: 8,
          ram_gb: 32,
          available_ram_gb: 22,
          loaded_model: "local:lmstudio-model",
          resident_models: [
            {
              model_id: "local:lmstudio-model",
              display_name: "LM Studio Pick",
              engine: "llamacpp",
              memory_bytes: 2 * 1024 ** 3,
              last_used_at: 300,
            },
          ],
        },
      }));

    const unloadLocalModel = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      unloaded: "local:qwen-gguf",
      process_released: true,
      is_loaded: false,
      loaded: ["local:llama-mlx"],
      current: "local:llama-mlx",
      memory: {
        active_bytes: 5 * 1024 ** 3,
        total_bytes: 32 * 1024 ** 3,
        used_bytes: 5 * 1024 ** 3,
        budget_bytes: 24 * 1024 ** 3,
        gpu_mem_gb: 5.0,
        gpu_mem_pct: 21,
        ram_gb: 32,
        available_ram_gb: 19,
        loaded_model: "local:llama-mlx",
        resident_models: [
          {
            model_id: "local:llama-mlx",
            display_name: "Llama 3.2 8B MLX",
            engine: "local_mlx",
            memory_bytes: 5 * 1024 ** 3,
            last_used_at: 200,
          },
        ],
      },
    })));

    renderModels({ models }, "en", { loadLocalModel, unloadLocalModel });
    await screen.findByTestId("local-models-list");
    expect(screen.getByTestId("local-models-active-memory").textContent).toBe("4.0 GB / 24.0 GB");

    await userEvent.click(screen.getByTestId("local-model-action-local:llama-mlx"));
    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("2 models loaded"));
    expect(screen.getByTestId("local-models-active-memory").textContent).toBe("9.0 GB / 24.0 GB");
    expect(screen.getByTestId("local-models-resident-mem-local:qwen-gguf").textContent).toBe("4.0 GB");
    expect(screen.getByTestId("local-models-resident-mem-local:llama-mlx").textContent).toBe("5.0 GB");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Unload");
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Unload");

    await userEvent.click(screen.getByTestId("local-models-resident-unload-local:qwen-gguf"));
    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("Llama 3.2 8B MLX"));
    expect(screen.getByTestId("local-models-active-memory").textContent).toBe("5.0 GB / 24.0 GB");
    expect(screen.getByTestId("local-model-action-local:qwen-gguf").textContent).toContain("Load");
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Unload");

    await userEvent.click(screen.getByTestId("local-model-action-local:lmstudio-model"));
    await waitFor(() => expect(screen.getByTestId("local-models-active-name").textContent).toBe("LM Studio Pick"));
    expect(screen.getByTestId("local-model-action-local:llama-mlx").textContent).toContain("Load");
    expect(screen.getByTestId("local-model-action-local:lmstudio-model").textContent).toContain("Unload");
    expect(screen.getByTestId("local-models-evicted-notice").textContent).toContain("Llama 3.2 8B MLX");
    expect(screen.getByTestId("local-models-evicted-notice").textContent).toContain("Unlisted Evicted");
  });

  it("ignores blank folder submissions and safely skips cache patch when query cache is empty", async () => {
    const updateLocalModelSettings = vi.fn(() => Promise.resolve(ok({
      status: "ok",
      custom_dirs: ["/added"],
      include_downloads: false,
      env_dirs: [],
      effective_roots: [],
    })));
    function Probe() {
      const hook = useLocalModels(undefined, "en");
      return (
        <div>
          <button type="button" onClick={() => void hook.addFolder("   ")}>blank</button>
          <button type="button" onClick={() => void hook.addFolder("/added")}>add</button>
        </div>
      );
    }

    vi.spyOn(localModelsApi, "updateLocalModelSettings").mockImplementation(updateLocalModelSettings as never);
    renderPage(<Probe />, {
      language: "en",
    });

    fireEvent.click(screen.getByText("blank"));
    expect(updateLocalModelSettings).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("add"));
    await waitFor(() => expect(updateLocalModelSettings).toHaveBeenCalledWith({ add_dir: "/added" }));
  });
});
