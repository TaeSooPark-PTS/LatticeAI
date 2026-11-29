import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { latticeApi } from "@/api/client";
import { indexingApi, type IndexingSource } from "@/api/indexing";
import { useAppStore } from "@/store/appStore";
import { t, type Language } from "@/i18n";
import { asArray, isRecord } from "@/lib/utils";


export type FolderHealth = {
  id: string;
  label: string;
  status: string;
  watchActive: boolean;
  total: number;
  indexed: number;
  failed: number;
  coverage: number | null;
  errors: Array<{ path: string; detail: string }>;
  deleted: number;
  rootPath: string;
};

function text(record: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const value = record[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return "";
}

function count(record: Record<string, unknown>, key: string): number {
  const value = Number(record[key]);
  return Number.isFinite(value) && value > 0 ? Math.round(value) : 0;
}

export function parseFolderHealth(data: unknown): {
  folders: FolderHealth[];
  vectorStatus: string;
  vectorPending: number;
} {
  const root = isRecord(data) ? data : {};
  const vector = isRecord(root.vector_freshness_global) ? root.vector_freshness_global : {};
  return {
    vectorStatus: text(vector, ["status"]) || "unavailable",
    vectorPending: count(vector, "pending_items"),
    folders: asArray<unknown>(root.folders).flatMap((raw): FolderHealth[] => {
      const folder = isRecord(raw) ? raw : {};
      const id = text(folder, ["id"]);
      if (!id) return [];
      const files = isRecord(folder.files) ? folder.files : {};
      const rawCoverage = folder.coverage;
      const deletedList = asArray<unknown>(folder.deleted);
      const deletedFromFiles = count(files, "deleted");
      return [{
        id,
        label: text(folder, ["label", "root_path"]) || id,
        rootPath: text(folder, ["root_path", "label"]) || "",
        status: text(folder, ["status"]),
        watchActive: folder.watch_active === true,
        total: count(files, "total"),
        indexed: count(files, "indexed"),
        failed: count(files, "failed"),
        deleted: deletedFromFiles > 0 ? deletedFromFiles : deletedList.length,
        coverage: typeof rawCoverage === "number" && Number.isFinite(rawCoverage) ? rawCoverage : null,
        errors: asArray<unknown>(folder.recent_errors).flatMap((entry) => {
          const error = isRecord(entry) ? entry : {};
          const detail = text(error, ["detail"]);
          return detail ? [{ path: text(error, ["path"]), detail }] : [];
        }),
      }];
    }),
  };
}

type PrunePreview = {
  nodes: number;
  edges: number;
  chunks: number;
  vectors: number;
  files: number;
};

function previewCounts(data: unknown): PrunePreview {
  const root = isRecord(data) ? data : {};
  const would = isRecord(root.would_remove) ? root.would_remove : {};
  const n = (key: string) => {
    const value = Number(would[key]);
    return Number.isFinite(value) && value > 0 ? Math.round(value) : 0;
  };
  const files = asArray<unknown>(root.files).length;
  return { nodes: n("nodes"), edges: n("edges"), chunks: n("chunks"), vectors: n("vectors"), files };
}

function FolderWatchControl({ source, language }: { source: IndexingSource; language: Language }) {
  const queryClient = useQueryClient();
  const action = useMutation({
    mutationFn: () => indexingApi.setWatching(source.id, !source.watch_enabled),
    onSuccess: async (result) => {
      if (!result.ok) return;
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["indexingSources"] }),
        queryClient.invalidateQueries({ queryKey: ["folderMemoryHealth"] }),
      ]);
    },
  });
  return (
    <div className="flex flex-wrap items-center gap-2">
      <button type="button" className="folder-memory-prune-open" disabled={action.isPending} onClick={() => action.mutate()}>
        {t(language, source.watch_enabled ? "capture.folderHealth.pause" : "capture.folderHealth.resume")}
      </button>
      <small
        role="alert"
        className={action.isError || action.data?.ok === false ? "text-xs text-destructive" : "sr-only"}
      >
        {action.isError || action.data?.ok === false
          ? (action.data?.ok === false && action.data.error
            ? action.data.error
            : t(language, "capture.folderHealth.watchError"))
          : ""}
      </small>
    </div>
  );
}

export function FolderMemoryHealthCard({ language }: { language: Language }) {
  const queryClient = useQueryClient();
  const workspaceId = useAppStore((state) => state.workspaceId);
  const sources = useQuery({
    queryKey: ["indexingSources", workspaceId],
    queryFn: indexingApi.sources,
  });
  const byId = new Map(sources.data?.data.sources.map((source) => [source.id, source]));
  const [previewFor, setPreviewFor] = React.useState<string | null>(null);
  const [preview, setPreview] = React.useState<PrunePreview | null>(null);
  const [pruneError, setPruneError] = React.useState("");
  const healthQ = useQuery({
    queryKey: ["folderMemoryHealth", workspaceId],
    queryFn: () => latticeApi.localFolderHealth(),
    staleTime: 30_000,
  });
  const parsed = React.useMemo(
    () => (healthQ.data?.ok ? parseFolderHealth(healthQ.data.data) : null),
    [healthQ.data],
  );
  const dryRun = useMutation({
    mutationFn: (path: string) => latticeApi.pruneFolderDeleted(path, false),
    onSuccess: (result, path) => {
      if (!result.ok) {
        setPruneError(result.error || t(language, "capture.folderHealth.prune.error", { reason: String(result.status) }));
        return;
      }
      setPreviewFor(path);
      setPreview(previewCounts(result.data));
      setPruneError("");
    },
    onError: (error: unknown) => {
      setPruneError(t(language, "capture.folderHealth.prune.error", { reason: String(error) }));
    },
  });
  const confirmPrune = useMutation({
    mutationFn: (path: string) => latticeApi.pruneFolderDeleted(path, true),
    onSuccess: (result) => {
      if (!result.ok) {
        setPruneError(result.error || t(language, "capture.folderHealth.prune.error", { reason: String(result.status) }));
        return;
      }
      setPreviewFor(null);
      setPreview(null);
      setPruneError("");
      void queryClient.invalidateQueries({ queryKey: ["folderMemoryHealth"] });
    },
    onError: (error: unknown) => {
      setPruneError(t(language, "capture.folderHealth.prune.error", { reason: String(error) }));
    },
  });
  if (!parsed || !parsed.folders.length) return null;

  return (
    <section className="folder-memory-health" data-testid="folder-memory-health">
      <h3>{t(language, "capture.folderHealth.title")}</h3>
      <ul>
        {parsed.folders.map((folder) => {
          const source = byId.get(folder.id);
          return (
          <li key={folder.id} data-testid={`folder-health-${folder.id}`}>
            <div className="folder-memory-head">
              <strong>{folder.label}</strong>
              <span className="folder-memory-coverage">
                {folder.coverage === null
                  ? t(language, "capture.folderHealth.unknown")
                  : t(language, "capture.folderHealth.coverage", {
                      percent: Math.round(folder.coverage * 100),
                      indexed: folder.indexed,
                      total: folder.total,
                    })}
              </span>
            </div>
            {folder.coverage === null ? null : (
              <div
                className="folder-memory-bar"
                role="progressbar"
                aria-valuenow={Math.round(folder.coverage * 100)}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <span style={{ width: `${Math.round(folder.coverage * 100)}%` }} />
              </div>
            )}
            {source ? <FolderWatchControl source={source} language={language} /> : null}
            {folder.watchActive ? (
              <small>{t(language, "capture.folderHealth.watching")}</small>
            ) : null}
            {folder.failed > 0 ? (
              <details className="folder-memory-errors">
                <summary>
                  {t(language, "capture.folderHealth.failed", { count: folder.failed })}
                </summary>
                <ul>
                  {folder.errors.map((error) => (
                    <li key={`${folder.id}-${error.path}-${error.detail}`}>
                      <code>{error.path}</code>
                      <span>{error.detail}</span>
                    </li>
                  ))}
                </ul>
              </details>
            ) : null}
            {folder.deleted > 0 && folder.rootPath ? (
              <div className="folder-memory-prune" data-testid={`folder-prune-${folder.id}`}>
                {previewFor === folder.rootPath && preview ? (
                  <div className="folder-memory-prune-preview" data-testid={`folder-prune-preview-${folder.id}`}>
                    <p>{t(language, "capture.folderHealth.prune.previewTitle")}</p>
                    <ul>
                      <li>{t(language, "capture.folderHealth.prune.files", { count: preview.files })}</li>
                      <li>{t(language, "capture.folderHealth.prune.nodes", { count: preview.nodes })}</li>
                      <li>{t(language, "capture.folderHealth.prune.edges", { count: preview.edges })}</li>
                      <li>{t(language, "capture.folderHealth.prune.chunks", { count: preview.chunks })}</li>
                      <li>{t(language, "capture.folderHealth.prune.vectors", { count: preview.vectors })}</li>
                    </ul>
                    <div className="folder-memory-prune-actions">
                      <button
                        type="button"
                        data-testid={`folder-prune-confirm-${folder.id}`}
                        disabled={confirmPrune.isPending}
                        onClick={() => confirmPrune.mutate(folder.rootPath)}
                      >
                        {t(language, "capture.folderHealth.prune.confirm")}
                      </button>
                      <button
                        type="button"
                        data-testid={`folder-prune-cancel-${folder.id}`}
                        onClick={() => {
                          setPreviewFor(null);
                          setPreview(null);
                        }}
                      >
                        {t(language, "capture.folderHealth.prune.cancel")}
                      </button>
                    </div>
                  </div>
                ) : (
                  <button
                    type="button"
                    className="folder-memory-prune-open"
                    data-testid={`folder-prune-open-${folder.id}`}
                    disabled={dryRun.isPending}
                    onClick={() => dryRun.mutate(folder.rootPath)}
                  >
                    {t(language, "capture.folderHealth.prune", { count: folder.deleted })}
                  </button>
                )}
              </div>
            ) : null}
          </li>
          );
        })}
      </ul>
      {parsed.vectorPending > 0 ? (
        <small className="folder-memory-vector">
          {t(language, "capture.folderHealth.vectorGlobal", { count: parsed.vectorPending })}
        </small>
      ) : null}
      {pruneError ? (
        <small className="folder-memory-prune-error" data-testid="folder-prune-error">
          {pruneError}
        </small>
      ) : null}
    </section>
  );
}
