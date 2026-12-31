import * as React from "react";
import { Cpu, FolderPlus, HardDrive, Loader2, RefreshCw, X } from "lucide-react";
import type { ApiResult } from "@/api/client";
import { DataPanel, EmptyState } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";
import { humanizeModelId } from "@/lib/utils";
import {
  formatByteSize,
  formatMemoryFootprint,
  localFitPresentation,
  localFormatLabelKey,
  localSourceLabelKey,
  matchesLocalModel,
} from "./libraryDomain";
import { useLocalModels } from "./hooks/useLocalModels";

export function LocalModelsSection({
  language,
  modelsResult,
}: {
  language: Language;
  modelsResult?: ApiResult<Record<string, unknown>>;
}) {
  const [folderInput, setFolderInput] = React.useState("");
  const {
    localModels,
    residentModels,
    budgetBytes,
    budgetPercent,
    customDirs,
    includeDownloads,
    memory,
    loadedDisplayName,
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
  } = useLocalModels(modelsResult?.data, language);

  async function handleAddSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const added = await addFolder(folderInput);
    if (added) setFolderInput("");
  }

  return (
    <DataPanel
      title={t(language, "library.local.title")}
      description={t(language, "library.local.desc")}
      result={modelsResult}
    >
      {() => {
        const activeTitle = residentModels.length > 1
          ? t(language, "library.local.activeMultiple", { count: residentModels.length })
          : loadedDisplayName || t(language, "library.local.activeNone");
        return (
          <div className="space-y-4" data-testid="local-models-section">
            <div
              className="space-y-3 rounded-lg border border-border bg-background/55 p-3"
              data-testid="local-models-active-summary"
            >
              <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-4 min-w-0">
                  <div className="flex items-center gap-2 min-w-0">
                    <Cpu className="h-4 w-4 shrink-0 text-primary" aria-hidden="true" />
                    <div className="min-w-0">
                      <div className="text-xs text-muted-foreground">{t(language, "library.local.activeLabel")}</div>
                      <div className="truncate text-sm font-semibold" data-testid="local-models-active-name">
                        {activeTitle}
                      </div>
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <HardDrive className="h-4 w-4 shrink-0 text-muted-foreground" aria-hidden="true" />
                    <div>
                      <div className="text-xs text-muted-foreground">{t(language, "library.local.memoryLabel")}</div>
                      <div className="text-sm font-semibold" data-testid="local-models-active-memory">
                        {formatMemoryFootprint(memory, language)}
                      </div>
                    </div>
                  </div>
                </div>
                {residentModels.length ? (
                  <Badge variant="success">{t(language, "library.model.loaded")}</Badge>
                ) : null}
              </div>

              {budgetBytes > 0 ? (
                <div className="h-1.5 overflow-hidden rounded-full bg-muted" data-testid="local-models-budget-bar">
                  <div className="h-full bg-primary transition-all" style={{ width: `${budgetPercent}%` }} />
                </div>
              ) : null}

              {residentModels.length ? (
                <div className="flex flex-wrap gap-2" data-testid="local-models-resident-list">
                  {residentModels.map((resident) => {
                    const unloadingThis =
                      transition?.kind === "unloading"
                      && matchesLocalModel({ id: resident.model_id, path: resident.model_id }, transition.id);
                    return (
                      <div
                        key={resident.model_id}
                        data-testid={`local-models-resident-${resident.model_id}`}
                        className="inline-flex items-center gap-2 rounded-md border border-border bg-background/75 px-2.5 py-1.5 text-xs"
                      >
                        <span className="max-w-[200px] truncate font-medium">{resident.display_name}</span>
                        <Badge variant="muted" data-testid={`local-models-resident-mem-${resident.model_id}`}>
                          {formatByteSize(resident.memory_bytes)}
                        </Badge>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={Boolean(transition)}
                          aria-label={t(language, "library.local.unloadModelAria", { name: resident.display_name })}
                          data-testid={`local-models-resident-unload-${resident.model_id}`}
                          onClick={() => void unloadModel(resident.model_id)}
                          className="h-6 px-2 text-xs"
                        >
                          {unloadingThis ? <Loader2 className="h-3 w-3 animate-spin" aria-hidden="true" /> : null}
                          {unloadingThis ? t(language, "library.local.unloading") : t(language, "library.local.unload")}
                        </Button>
                      </div>
                    );
                  })}
                </div>
              ) : null}
            </div>

            <div className="space-y-3 rounded-lg border border-border bg-background/40 p-3" data-testid="local-models-controls">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap items-center gap-3">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={rescanning}
                    data-testid="local-models-rescan"
                    onClick={() => void rescan()}
                  >
                    <RefreshCw className={`h-3.5 w-3.5 ${rescanning ? "animate-spin" : ""}`} aria-hidden="true" />
                    {rescanning ? t(language, "library.local.rescanning") : t(language, "library.local.rescan")}
                  </Button>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={includeDownloads}
                      disabled={settingsBusy}
                      data-testid="local-models-downloads-toggle"
                      onClick={() => void toggleDownloads()}
                      className={`inline-flex items-center gap-2 rounded-full border px-3 py-1 text-xs font-medium transition ${
                        includeDownloads
                          ? "border-primary/40 bg-primary/15 text-primary"
                          : "border-border bg-background text-muted-foreground"
                      }`}
                    >
                      <span
                        aria-hidden="true"
                        className={`inline-block h-2.5 w-2.5 rounded-full ${
                          includeDownloads ? "bg-primary" : "bg-muted-foreground/40"
                        }`}
                      />
                      {t(language, "library.local.downloadsToggle")}
                    </button>
                    <span className="text-xs text-muted-foreground">{t(language, "library.local.downloadsHint")}</span>
                  </div>
                </div>
              </div>

              <form className="flex flex-wrap items-center gap-2" onSubmit={(event) => void handleAddSubmit(event)}>
                <Input
                  value={folderInput}
                  onChange={(event) => setFolderInput(event.target.value)}
                  aria-label={t(language, "library.local.folderInputLabel")}
                  placeholder={t(language, "library.local.folderPlaceholder")}
                  disabled={settingsBusy}
                  className="h-8 flex-1 min-w-[200px] text-xs"
                  data-testid="local-models-folder-input"
                />
                <Button
                  type="submit"
                  variant="outline"
                  size="sm"
                  disabled={settingsBusy || !folderInput.trim()}
                  data-testid="local-models-add-folder"
                >
                  <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                  {t(language, "library.local.addFolder")}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  disabled={settingsBusy}
                  data-testid="local-models-browse-folder"
                  onClick={() => void browseAndAddFolder()}
                >
                  {t(language, "library.local.browseFolder")}
                </Button>
              </form>

              {customDirs.length ? (
                <div className="flex flex-wrap gap-2" data-testid="local-models-custom-dirs">
                  {customDirs.map((dir, index) => (
                    <span
                      key={dir}
                      className="inline-flex items-center gap-1.5 rounded-md border border-border bg-background/70 px-2 py-1 text-xs"
                    >
                      <span className="max-w-[260px] truncate">{dir}</span>
                      <button
                        type="button"
                        disabled={settingsBusy}
                        aria-label={t(language, "library.local.removeFolderAria", { path: dir })}
                        data-testid={`local-models-remove-dir-${index}`}
                        onClick={() => void removeFolder(dir)}
                        className="rounded p-0.5 text-muted-foreground hover:bg-muted hover:text-foreground disabled:opacity-40"
                      >
                        <X className="h-3 w-3" aria-hidden="true" />
                      </button>
                    </span>
                  ))}
                </div>
              ) : null}
            </div>

            {evictedNames.length ? (
              <div
                className="rounded-lg border border-amber-500/30 bg-amber-500/10 p-3 text-xs"
                role="status"
                data-testid="local-models-evicted-notice"
              >
                {t(language, "library.local.evictedNotice", { models: evictedNames.join(", ") })}
              </div>
            ) : null}

            {actionError ? (
              <div
                className="rounded-lg border border-destructive/30 bg-destructive/10 p-3 text-xs text-destructive"
                role="alert"
                data-testid="local-models-error"
              >
                {actionError}
              </div>
            ) : null}

            {localModels.length ? (
              <div className="grid gap-2" data-testid="local-models-list">
                {localModels.map((model) => {
                  const fit = localFitPresentation(model.fit_status);
                  const transitionKind = transition && matchesLocalModel(model, transition.id) ? transition.kind : null;
                  const isTransitioning = transitionKind !== null;
                  const buttonLabel = transitionKind
                    ? t(language, transitionKind === "unloading" ? "library.local.unloading" : "library.local.loading")
                    : model.is_loaded
                      ? t(language, "library.local.unload")
                      : t(language, "library.local.load");
                  return (
                    <div
                      key={model.id}
                      data-testid={`local-model-row-${model.id}`}
                      className="flex flex-col sm:flex-row items-start sm:items-center justify-between gap-3 rounded-lg border border-border bg-background/55 p-3"
                    >
                      <div className="min-w-0 space-y-1.5">
                        <div className="truncate text-sm font-semibold">
                          {model.display_name || humanizeModelId(model.id)}
                        </div>
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge variant="muted" data-testid="local-model-source">
                            {t(language, localSourceLabelKey(model.source))}
                          </Badge>
                          <Badge variant="muted" data-testid="local-model-format">
                            {t(language, localFormatLabelKey(model.format))}
                          </Badge>
                          <Badge variant="muted" data-testid="local-model-size">
                            {formatByteSize(model.size_bytes)}
                          </Badge>
                          <Badge variant={fit.variant} data-testid="local-model-fit">
                            {t(language, fit.labelKey)}
                          </Badge>
                        </div>
                      </div>
                      <Button
                        type="button"
                        variant={model.is_loaded ? "outline" : "default"}
                        size="sm"
                        disabled={Boolean(transition)}
                        data-testid={`local-model-action-${model.id}`}
                        onClick={() => void (model.is_loaded ? unloadModel(model.id) : loadModel(model))}
                      >
                        {isTransitioning ? <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" /> : null}
                        {buttonLabel}
                      </Button>
                    </div>
                  );
                })}
              </div>
            ) : (
              <EmptyState
                title={t(language, "library.local.emptyTitle")}
                detail={t(language, "library.local.emptyDetail")}
              />
            )}
          </div>
        );
      }}
    </DataPanel>
  );
}
