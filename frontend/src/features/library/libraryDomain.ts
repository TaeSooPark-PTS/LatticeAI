import type {
  DiscoveredLocalModel,
  ResidentModelMemory,
  RuntimeMemoryState,
} from "@/api/localModels";
import { t, type Language } from "@/i18n";
import { asArray, humanizeModelId } from "@/lib/utils";

export const MODEL_STATUS_KEYS = new Set([
  "loaded", "ready", "download_required", "unavailable", "unsupported",
]);

export function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

export function embeddingStateLabel(state: unknown, language: Language) {
  const value = String(state || "").toLowerCase();
  if (value === "production") return t(language, "library.embedding.state.production");
  if (value === "fallback" || value === "hash" || value === "local") {
    return t(language, "library.embedding.state.fallback");
  }
  if (value === "unavailable") return t(language, "library.embedding.state.unavailable");
  return t(language, "library.embedding.state.unknown");
}

export function describeComputer(profile: Record<string, unknown> | undefined, language: Language) {
  const os = String(profile?.os || "").toLowerCase();
  const arch = String(profile?.arch || "").toLowerCase();
  if (!os) return t(language, "library.value.detected");
  if (os === "darwin" && arch.startsWith("arm")) return t(language, "library.runtime.appleSilicon");
  if (os === "darwin") return "Mac";
  if (os === "win32" || os.startsWith("win")) return "Windows";
  if (os === "linux") return "Linux";
  return t(language, "library.runtime.thisComputer");
}

export function isUntranslatedProse(text: string) {
  if (/[ㄱ-힝]/u.test(text)) return false;
  return text.trim().split(/\s+/).length >= 6;
}

export function localizeModelMessage(
  message: unknown,
  language: Language,
  mode: string,
  fallbackKey = "library.model.notReady",
) {
  const text = String(message);
  if (language === "ko" && isUntranslatedProse(text)) return t(language, fallbackKey);
  if (mode !== "basic") return text;
  const localized = text
    .replace(/gemma4_unified/gi, t(language, "library.model.localFormat"))
    .replace(/mlx[-_ ]?vlm|mlx[-_ ]?lm|local_mlx|\bmlx\b|\bgguf\b|\bollama\b|hugging face/gi, t(language, "library.model.localSupport"))
    .replace(/runtime/gi, t(language, "library.model.support"))
    .replace(/model_type/gi, t(language, "library.model.format"));
  return language === "en"
    ? localized
      .replace(/this local model format local model support format/gi, t(language, "library.model.localFormat"))
      .replace(/local model support model support/gi, t(language, "library.model.localSupport"))
    : localized;
}

function catalogRank(
  model: Record<string, unknown>,
  loadedIds: string[],
  currentId: string,
) {
  const id = String(model.id || model.model_id || "");
  if (model.category === "embedding" || model.role === "embedding" || model.task === "embedding") return 4;
  if (id && (loadedIds.includes(id) || id === currentId)) return 0;
  if (model.load_available || model.load_status === "ready") return 1;
  if (model.pulled) return 2;
  return 3;
}

export function deriveActiveModelView(modelsData: unknown) {
  const payload = asRecord(modelsData);
  const loadedIds = asArray<string>(payload.loaded);
  const currentId = String(payload.current || loadedIds[0] || "");
  const catalog = [
    ...asArray<Record<string, unknown>>(payload.catalog),
    ...asArray<Record<string, unknown>>(payload.recommended),
    ...asArray<Record<string, unknown>>(payload.models),
  ];
  const modelId = (model: Record<string, unknown>) => String(model.id || model.model_id || "");
  const activeEntry = currentId ? catalog.find((model) => modelId(model) === currentId) : undefined;
  const activeName = String(activeEntry?.name || "") || (currentId ? humanizeModelId(currentId) : "");
  const alternatives = catalog
    .filter((model) => {
      const id = modelId(model);
      if (!id || id === currentId || loadedIds.includes(id)) return false;
      if (model.download_required) return false;
      if (asRecord(model.runtime_compatibility).supported === false) return false;
      if (model.load_status === "unsupported") return false;
      return Boolean(model.load_available) || model.load_status === "ready";
    })
    .slice(0, 3);

  return { loadedIds, currentId, activeName, alternatives, modelId };
}

export function deriveModelsPanelView(
  modelsData: unknown,
  recsData: unknown,
  language: Language,
) {
  const modelsPayload = asRecord(modelsData);
  const recsPayload = asRecord(recsData);
  const recsBlock = asRecord(recsPayload.recommendations);
  const loadedIds = asArray<string>(modelsPayload.loaded);
  const currentId = String(modelsPayload.current || "");

  const catalog = [
    ...asArray<Record<string, unknown>>(modelsPayload.catalog),
    ...asArray<Record<string, unknown>>(modelsPayload.recommended),
  ]
    .map((model, index) => ({ model, index }))
    .sort((a, b) => catalogRank(a.model, loadedIds, currentId) - catalogRank(b.model, loadedIds, currentId) || a.index - b.index)
    .map((entry) => entry.model);

  const recommendationRows = asArray<Record<string, unknown>>(recsBlock.models);
  const recommendationById = new Map(recommendationRows.map((item) => [String(item.id), item]));
  const current = catalog.find((model) => {
    const id = String(model.id || "");
    return Boolean(id) && (loadedIds.includes(id) || id === currentId);
  });
  const topPick = (recsBlock.top_pick || null) as Record<string, unknown> | null;
  const rawEmbeddingRec = (
    recsBlock.embedding_recommendation
    || modelsPayload.embedding_recommendation
    || recommendationRows.find((item) => item.category === "embedding" || item.role === "embedding" || /embeddinggemma/i.test(String(item.id || "")))
    || null
  ) as Record<string, unknown> | null;

  const embeddingRecId = String(rawEmbeddingRec?.hf_repo_id || rawEmbeddingRec?.id || "google/embeddinggemma-2");
  const embeddingRecLoadId = String(rawEmbeddingRec?.recommended_load_id || rawEmbeddingRec?.id || "google/embeddinggemma-2");
  const embeddingRecEngine = String(rawEmbeddingRec?.recommended_engine || "local_mlx");
  const embeddingRecName = String(rawEmbeddingRec?.name || t(language, "library.embedding.recommend.title"));
  const embeddingRecSize = String(rawEmbeddingRec?.size || "0.4GB");
  const embeddingFallbackRepo = String(
    asRecord(rawEmbeddingRec?.gated_fallback).fallback_repo
      || rawEmbeddingRec?.mlx_repo_id
      || "mlx-community/embeddinggemma-2-4bit",
  );
  const embeddingLoaded = loadedIds.includes(embeddingRecId)
    || loadedIds.includes(embeddingRecLoadId)
    || currentId === embeddingRecId
    || currentId === embeddingRecLoadId;

  return {
    loadedIds,
    currentId,
    catalog,
    recommendationById,
    current,
    topPick,
    embeddingRecId,
    embeddingRecLoadId,
    embeddingRecEngine,
    embeddingRecName,
    embeddingRecSize,
    embeddingFallbackRepo,
    embeddingLoaded,
  };
}

export function formatModelProvenanceChain(
  model: Record<string, unknown>,
  recommendation: Record<string, unknown>,
): string {
  const country = String(model.source_country || recommendation.source_country || "").trim();
  const company = String(
    model.source_company
      || recommendation.source_company
      || model.provider
      || recommendation.provider
      || model.organization
      || recommendation.organization
      || "",
  ).trim();
  const execution = String(
    model.execution_method || recommendation.execution_method || "",
  ).trim();
  return [country, company, execution].filter(Boolean).join(" → ");
}

const LOCAL_SOURCE_KEYS = new Set([
  "managed", "hf_cache", "downloads", "lmstudio", "ollama", "custom",
]);

const LOCAL_FORMAT_KEYS = new Set(["gguf", "mlx", "ollama"]);

export function formatByteSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const gib = 1024 ** 3;
  if (bytes >= gib) return `${(bytes / gib).toFixed(1)} GB`;
  const mib = 1024 ** 2;
  if (bytes >= mib) return `${Math.round(bytes / mib)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

export function localSourceLabelKey(source: string): string {
  return LOCAL_SOURCE_KEYS.has(source) ? `library.local.source.${source}` : "library.local.source.custom";
}

export function localFormatLabelKey(format: string): string {
  return LOCAL_FORMAT_KEYS.has(format) ? `library.local.format.${format}` : "library.local.format.gguf";
}

export function localFitPresentation(fitStatus: string): {
  labelKey: string;
  variant: "success" | "warning" | "danger" | "muted";
} {
  if (fitStatus === "fits") return { labelKey: "library.local.fit.fits", variant: "success" };
  if (fitStatus === "tight") return { labelKey: "library.local.fit.tight", variant: "warning" };
  if (fitStatus === "too_large") return { labelKey: "library.local.fit.too_large", variant: "danger" };
  return { labelKey: "library.local.fit.unknown", variant: "muted" };
}

export function formatMemoryFootprint(
  memory: Partial<RuntimeMemoryState>,
  language: Language,
): string {
  const usedBytes = Number(memory.used_bytes || memory.active_bytes || 0);
  const budgetBytes = Number(memory.budget_bytes || memory.total_bytes || 0);
  const gpuGb = Number(memory.gpu_mem_gb || 0);
  const used = usedBytes > 0
    ? formatByteSize(usedBytes)
    : gpuGb > 0
      ? `${gpuGb.toFixed(1)} GB`
      : t(language, "library.local.memoryIdle");
  if (budgetBytes > 0) {
    return t(language, "library.local.memoryOf", { used, total: formatByteSize(budgetBytes) });
  }
  return used;
}

export function normalizeModelId(id: string): string {
  return id.split("::")[0]!;
}

function modelBody(id: string): string {
  return normalizeModelId(id).replace(/^(?:local_mlx|llamacpp|ollama):/, "");
}

export function matchesLocalModel(
  model: Pick<DiscoveredLocalModel, "id" | "path">,
  candidateId: string,
): boolean {
  const normalized = normalizeModelId(candidateId);
  if (!normalized) return false;
  if (normalizeModelId(model.id) === normalized) return true;
  const body = modelBody(normalized);
  return modelBody(model.id) === body || model.path === body;
}

export function syncLocalModelsLoaded(
  rawModels: unknown,
  loadedIds: string[],
  currentId: string | null,
): DiscoveredLocalModel[] {
  const activeIds = [...loadedIds, ...(currentId ? [currentId] : [])];
  return asArray<DiscoveredLocalModel>(rawModels).map((item) => ({
    ...item,
    is_loaded: activeIds.some((candidate) => matchesLocalModel(item, candidate)),
  }));
}

export function deriveLocalModelsView(modelsData: unknown) {
  const payload = asRecord(modelsData);
  const loadedIds = asArray<string>(payload.loaded);
  const memory = asRecord(payload.memory) as Partial<RuntimeMemoryState>;
  const discovery = asRecord(payload.local_discovery);
  const rawModels = asArray<DiscoveredLocalModel>(payload.local_models);
  const rawResidents = asArray<ResidentModelMemory>(memory.resident_models);
  const hasExplicitState =
    "current" in payload
    || "loaded" in payload
    || "loaded_model" in memory
    || "resident_models" in memory;
  const rawLoadedId = String(memory.loaded_model || payload.current || loadedIds[0] || "");
  const activeIds = [
    ...loadedIds,
    ...(rawLoadedId ? [rawLoadedId] : []),
    ...rawResidents.map((item) => item.model_id),
  ];
  const hasActiveIds = activeIds.some((id) => Boolean(normalizeModelId(id)));
  const localModels = rawModels.map((item) => ({
    ...item,
    is_loaded: hasActiveIds
      ? activeIds.some((candidate) => matchesLocalModel(item, candidate))
      : !hasExplicitState && Boolean(item.is_loaded),
  }));
  const catalog = [
    ...asArray<Record<string, unknown>>(payload.catalog),
    ...asArray<Record<string, unknown>>(payload.recommended),
    ...asArray<Record<string, unknown>>(payload.models),
  ];
  const resolveName = (id: string, preferred?: string) => {
    if (preferred) return preferred;
    const localMatch = localModels.find((item) => matchesLocalModel(item, id));
    if (localMatch?.display_name) return localMatch.display_name;
    const norm = normalizeModelId(id);
    const catalogMatch = catalog.find((item) => {
      const cid = normalizeModelId(String(item.id || item.model_id || ""));
      return Boolean(cid) && (cid === norm || modelBody(cid) === modelBody(norm));
    });
    return String(catalogMatch?.name || "") || humanizeModelId(modelBody(id));
  };
  const loadedLocal = rawLoadedId
    ? localModels.find((item) => matchesLocalModel(item, rawLoadedId))
    : localModels.find((item) => item.is_loaded);
  const loadedModelId = rawLoadedId || loadedLocal?.id || "";
  const loadedDisplayName = loadedModelId ? resolveName(loadedModelId) : "";
  const residentModels: ResidentModelMemory[] = rawResidents.length
    ? rawResidents.map((item) => ({
      ...item,
      display_name: resolveName(item.model_id, item.display_name),
    }))
    : loadedModelId
      ? [{
        model_id: loadedModelId,
        display_name: loadedDisplayName,
        engine: loadedLocal?.engine || "",
        memory_bytes: Number(memory.used_bytes || memory.active_bytes || 0),
        last_used_at: 0,
      }]
      : [];
  const usedBytes = Number(memory.used_bytes || memory.active_bytes || 0);
  const budgetBytes = Number(memory.budget_bytes || memory.total_bytes || 0);
  const budgetPercent = budgetBytes > 0 ? Math.min(100, Math.round((usedBytes / budgetBytes) * 100)) : 0;
  const customDirs = asArray<string>(discovery.custom_dirs);
  const includeDownloads = Boolean(discovery.include_downloads);
  return {
    localModels,
    residentModels,
    budgetBytes,
    budgetPercent,
    customDirs,
    includeDownloads,
    memory,
    loadedModelId,
    loadedDisplayName,
  };
}
