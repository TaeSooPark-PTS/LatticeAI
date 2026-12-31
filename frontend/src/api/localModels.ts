import { get, post } from "./base";

export type LocalModelFormat = "gguf" | "mlx" | "ollama";
export type LocalModelEngine = "llamacpp" | "local_mlx" | "ollama";
export type LocalModelSource = "managed" | "hf_cache" | "downloads" | "lmstudio" | "ollama" | "custom";
export type LocalModelFitStatus = "fits" | "tight" | "too_large" | "unknown";

export type DiscoveredLocalModel = {
  id: string;
  display_name: string;
  format: LocalModelFormat | string;
  engine: LocalModelEngine | string;
  path: string;
  source: LocalModelSource | string;
  size_bytes: number;
  companion_mmproj?: string | null;
  companion_lora?: string | null;
  companion_dflash?: string | null;
  fit_status: LocalModelFitStatus | string;
  is_loaded: boolean;
};

export type ScannedModelRoot = {
  path: string;
  source: string;
  exists: boolean;
};

export type LocalDiscoveryState = {
  custom_dirs: string[];
  include_downloads: boolean;
  scanned_roots: ScannedModelRoot[];
  last_scanned_at: number;
};

export type ResidentModelMemory = {
  model_id: string;
  display_name: string;
  engine: string;
  memory_bytes: number;
  last_used_at: number;
};

export type RuntimeMemoryState = {
  active_bytes: number;
  total_bytes: number;
  gpu_mem_gb: number;
  gpu_mem_pct: number;
  ram_gb: number;
  available_ram_gb: number | null;
  loaded_model: string | null;
  budget_bytes?: number;
  used_bytes?: number;
  resident_models?: ResidentModelMemory[];
};

export type LocalRescanResponse = {
  status: string;
  local_models: DiscoveredLocalModel[];
  local_discovery: LocalDiscoveryState;
  memory: RuntimeMemoryState;
};

export type LocalModelSettingsResponse = {
  status?: string;
  custom_dirs: string[];
  include_downloads: boolean;
  env_dirs: string[];
  effective_roots: ScannedModelRoot[];
  local_models?: DiscoveredLocalModel[];
  local_discovery?: LocalDiscoveryState;
};

export type LocalModelSettingsPatch = {
  add_dir?: string;
  remove_dir?: string;
  custom_dirs?: string[];
  include_downloads?: boolean;
};

export type LocalModelLoadResponse = {
  status?: string;
  is_loaded?: boolean;
  current?: string | null;
  loaded?: string[];
  evicted?: string[];
  memory?: RuntimeMemoryState;
};

export type LocalModelUnloadResponse = {
  status: string;
  unloaded: string;
  process_released: boolean;
  is_loaded: boolean;
  loaded: string[];
  current: string | null;
  memory: RuntimeMemoryState;
};

const EMPTY_DISCOVERY: LocalDiscoveryState = {
  custom_dirs: [],
  include_downloads: false,
  scanned_roots: [],
  last_scanned_at: 0,
};

const EMPTY_MEMORY: RuntimeMemoryState = {
  active_bytes: 0,
  total_bytes: 0,
  gpu_mem_gb: 0,
  gpu_mem_pct: 0,
  ram_gb: 0,
  available_ram_gb: null,
  loaded_model: null,
  budget_bytes: 0,
  used_bytes: 0,
  resident_models: [],
};

export const localModelsApi = {
  rescanLocalModels: (includeDownloads?: boolean) =>
    post<LocalRescanResponse>(
      "/models/local/rescan",
      includeDownloads === undefined ? {} : { include_downloads: includeDownloads },
      { status: "error", local_models: [], local_discovery: EMPTY_DISCOVERY, memory: EMPTY_MEMORY },
    ),
  localModelSettings: () =>
    get<LocalModelSettingsResponse>("/models/local/settings", {
      custom_dirs: [],
      include_downloads: false,
      env_dirs: [],
      effective_roots: [],
    }),
  updateLocalModelSettings: (body: LocalModelSettingsPatch) =>
    post<LocalModelSettingsResponse>("/models/local/settings", body, {
      custom_dirs: [],
      include_downloads: false,
      env_dirs: [],
      effective_roots: [],
    }),
  loadLocalModel: (modelId: string, engine?: string | null, path?: string | null) =>
    post<LocalModelLoadResponse>(
      "/models/load",
      {
        model_id: modelId,
        engine: engine ?? null,
        ...(path ? { path } : {}),
        allow_download: false,
      },
      {},
    ),
  unloadLocalModel: (modelId: string) =>
    post<LocalModelUnloadResponse>(
      "/models/unload",
      { model_id: modelId },
      {
        status: "error",
        unloaded: "",
        process_released: false,
        is_loaded: false,
        loaded: [],
        current: null,
        memory: EMPTY_MEMORY,
      },
    ),
};
