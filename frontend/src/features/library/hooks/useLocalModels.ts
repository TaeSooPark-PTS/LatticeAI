import * as React from "react";
import { useQueryClient } from "@tanstack/react-query";
import { latticeApi, type ApiResult } from "@/api/client";
import {
  localModelsApi,
  type DiscoveredLocalModel,
  type LocalModelSettingsPatch,
} from "@/api/localModels";
import { t, type Language } from "@/i18n";
import { humanizeModelId } from "@/lib/utils";
import {
  deriveLocalModelsView,
  matchesLocalModel,
  normalizeModelId,
  syncLocalModelsLoaded,
} from "../libraryDomain";

export type LocalModelTransition = {
  id: string;
  kind: "loading" | "unloading";
};

export function useLocalModels(modelsData: unknown, language: Language) {
  const qc = useQueryClient();
  const [rescanning, setRescanning] = React.useState(false);
  const [settingsBusy, setSettingsBusy] = React.useState(false);
  const [transition, setTransition] = React.useState<LocalModelTransition | null>(null);
  const [actionError, setActionError] = React.useState<string | null>(null);
  const [evictedNames, setEvictedNames] = React.useState<string[]>([]);

  const view = deriveLocalModelsView(modelsData);

  function patchModelsCache(
    updater: Record<string, unknown> | ((prevData: Record<string, unknown>) => Record<string, unknown>),
  ) {
    qc.setQueryData<ApiResult<Record<string, unknown>> | undefined>(["models"], (prev) => {
      if (!prev || !prev.ok) return prev;
      const patch = typeof updater === "function" ? updater(prev.data) : updater;
      return { ...prev, data: { ...prev.data, ...patch } };
    });
  }

  async function rescan() {
    setRescanning(true);
    setActionError(null);
    const result = await localModelsApi.rescanLocalModels(view.includeDownloads);
    setRescanning(false);
    if (!result.ok) {
      setActionError(result.error || t(language, "library.local.actionFailed"));
      return;
    }
    patchModelsCache({
      local_models: result.data.local_models,
      local_discovery: result.data.local_discovery,
      memory: result.data.memory,
    });
    await qc.invalidateQueries({ queryKey: ["models"] });
  }

  async function applySettings(patch: LocalModelSettingsPatch): Promise<boolean> {
    setSettingsBusy(true);
    setActionError(null);
    const result = await localModelsApi.updateLocalModelSettings(patch);
    setSettingsBusy(false);
    if (!result.ok) {
      setActionError(result.error || t(language, "library.local.actionFailed"));
      return false;
    }
    patchModelsCache({
      ...(result.data.local_models ? { local_models: result.data.local_models } : {}),
      local_discovery: result.data.local_discovery ?? {
        custom_dirs: result.data.custom_dirs,
        include_downloads: result.data.include_downloads,
        scanned_roots: result.data.effective_roots,
        last_scanned_at: 0,
      },
    });
    await qc.invalidateQueries({ queryKey: ["models"] });
    return true;
  }

  function toggleDownloads() {
    return applySettings({ include_downloads: !view.includeDownloads });
  }

  async function addFolder(rawPath: string): Promise<boolean> {
    const trimmed = rawPath.trim();
    if (!trimmed) return false;
    return applySettings({ add_dir: trimmed });
  }

  async function browseAndAddFolder(): Promise<boolean> {
    const chosen = await latticeApi.selectFolder();
    if (!chosen) return false;
    return addFolder(chosen);
  }

  function removeFolder(path: string) {
    return applySettings({ remove_dir: path });
  }

  async function loadModel(model: DiscoveredLocalModel) {
    setTransition({ id: model.id, kind: "loading" });
    setActionError(null);
    setEvictedNames([]);
    const result = await localModelsApi.loadLocalModel(model.id, model.engine, model.path);
    setTransition(null);
    if (!result.ok) {
      setActionError(result.error || t(language, "library.local.actionFailed"));
      return;
    }
    const residentIds = result.data.memory?.resident_models?.map((item) => item.model_id);
    const nextCurrent = result.data.current ?? model.id;
    const nextLoaded = result.data.loaded ?? (residentIds?.length ? residentIds : [model.id]);
    const evicted = result.data.evicted ?? [];
    if (evicted.length) {
      setEvictedNames(
        evicted.map((id) => {
          const match = view.localModels.find((entry) => matchesLocalModel(entry, id));
          return match?.display_name || humanizeModelId(normalizeModelId(id));
        }),
      );
    }
    patchModelsCache((prevData) => ({
      current: nextCurrent,
      loaded: nextLoaded,
      local_models: syncLocalModelsLoaded(prevData.local_models, nextLoaded, nextCurrent),
      ...(result.data.memory ? { memory: result.data.memory } : {}),
    }));
    await qc.invalidateQueries({ queryKey: ["models"] });
  }

  async function unloadModel(modelId: string) {
    setTransition({ id: modelId, kind: "unloading" });
    setActionError(null);
    setEvictedNames([]);
    const result = await localModelsApi.unloadLocalModel(modelId);
    setTransition(null);
    if (!result.ok) {
      setActionError(result.error || t(language, "library.local.actionFailed"));
      return;
    }
    patchModelsCache((prevData) => ({
      current: result.data.current,
      loaded: result.data.loaded,
      local_models: syncLocalModelsLoaded(prevData.local_models, result.data.loaded, result.data.current),
      memory: result.data.memory,
    }));
    await qc.invalidateQueries({ queryKey: ["models"] });
  }

  return {
    ...view,
    rescanning,
    settingsBusy,
    transition,
    actionError,
    evictedNames,
    rescan,
    toggleDownloads,
    addFolder,
    browseAndAddFolder,
    removeFolder,
    loadModel,
    unloadModel,
  };
}
