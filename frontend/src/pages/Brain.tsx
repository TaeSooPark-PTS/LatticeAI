import { MemoryStageHeader } from "@/features/brain/MemoryStageHeader";
import * as React from "react";
import "@/i18n/brain";
import "@/i18n/canvas";
import "@/i18n/workspace";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, BrainCircuit, DatabaseBackup, Frame, Layers3, Search, Share2, Sparkles } from "lucide-react";
import { latticeApi, type SearchSortBy } from "@/api/client";
import { LazyPanel } from "@/components/ErrorBoundary";
import { ActionButton, DataPanel, EmptyState, LoadingPanel, OperationResult, PageTabs, StatGrid, Tabs } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { SearchFilters } from "@/features/search/SearchFilters";
import { SearchResults } from "@/features/search/SearchResults";
import { EMPTY_SEARCH_FILTERS, isReversedRange, savedSearchFilters, searchFilterBody } from "@/features/search/searchFilterModel";
import { StaleEmbedderNotice, VectorFreshnessNotice } from "@/features/brain/BrainSignals";
import { MultiHopSynthesisView } from "@/features/brain/MultiHopSynthesisView";
import { SelfModelPanel } from "@/features/brain/SelfModelPanel";
import { MemoryListPanel } from "@/features/brain/MemoryListPanel";
import { useAppStore } from "@/store/appStore";
import { t, type Language } from "@/i18n";
import { asArray, fmtNumber } from "@/lib/utils";
import { isRecord } from "./brain/graphExplorer";
import { sourceCreatedAt, sourceType } from "./brain/sourceMeta";
import { navigateHash } from "@/features/brain/navigation";

const DigitalBrainExplorer = React.lazy(() =>
  import("./brain/DigitalBrainExplorer").then((module) => ({ default: module.DigitalBrainExplorer })),
);

const ConnectedCanvas = React.lazy(() => import("@/features/canvas/ConnectedCanvas"));

const BrainGovernanceHub = React.lazy(() =>
  import("@/features/brain/governance/BrainGovernanceHub").then((module) => ({
    default: module.BrainGovernanceHub,
  })),
);

type BrainTab = "knowledge" | "memory";

type BrainView = BrainTab | "graph" | "canvas";

const tabs: Array<{ id: BrainTab; labelKey: string }> = [
  { id: "knowledge", labelKey: "brain.tab.knowledge" },
  { id: "memory", labelKey: "brain.tab.memory" },
];

const viewPaths: Record<BrainView, string> = {
  knowledge: "hybrid-search",
  memory: "memory",
  graph: "knowledge-graph",
  canvas: "brain/canvas",
};

const SavedCollections = React.lazy(() => import("@/features/search/SavedCollections").then((module) => ({ default: module.SavedCollections })));

export function BrainPage({ initialTab, collectionId }: { initialTab?: string; collectionId?: string | null }) {
  const language = useAppStore((state) => state.language);
  const workspace = useAppStore((state) => state.workspaceId);
  const [view, setView] = React.useState<BrainView>(() => normalizeBrainView(initialTab));
  React.useEffect(() => {
    setView(normalizeBrainView(initialTab));
  }, [initialTab]);
  const selectView = (next: BrainView) => {
    setView(next);
    navigateHash("/" + viewPaths[next]);
  };
  const isGraph = view === "graph";
  const isCanvas = view === "canvas";
  const mapped = isGraph || isCanvas;
  const graph = useQuery({ queryKey: ["graph"], queryFn: latticeApi.graph, enabled: mapped });
  const coverage = useQuery({ queryKey: ["coverage"], queryFn: latticeApi.graphCoverage });

  return (
    <div className="product-page memory-page space-y-5">
      <header className="brain-layer-header">
        <div>
          <div className="page-kicker"><BrainCircuit className="h-4 w-4" /> {viewLabel(language, view)}</div>
          <h1>{t(language, isCanvas ? "canvas.title" : `brain.headline.${view}`)}</h1>
        </div>
        <CoverageMeter language={language} data={coverage.data?.data as Record<string, unknown> | undefined} />
      </header>
      <PageTabs active={view}>
        {mapped ? (
          <nav className="memory-subview-bar" aria-label={t(language, "brain.graph.subviewAria")}>
            <button type="button" className="memory-subview-back" onClick={() => selectView("knowledge")}>
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
              {t(language, "brain.graph.back")}
            </button>
            <span className="memory-subview-title">{viewLabel(language, view)}</span>
          </nav>
        ) : (
          <Tabs tabs={tabs.map((item) => ({ id: item.id, label: t(language, item.labelKey) }))} value={view} onChange={(id) => selectView(id as BrainTab)} />
        )}
      </PageTabs>
      <StaleEmbedderNotice language={language} />
      <VectorFreshnessNotice language={language} />

      {view === "knowledge" ? (
        <HybridSearch
          onOpenGraphNode={(nodeId) => {
            useAppStore.getState().setFocusedGraphNodeId(nodeId);
            selectView("graph");
          }}
        />
      ) : null}
      {view === "knowledge" ? (
        <React.Suspense fallback={null}><SavedCollections key={workspace} language={language} focusId={collectionId} /></React.Suspense>
      ) : null}
      {view === "memory" ? <UnifiedMemoryPanel /> : null}
      {mapped ? (
        graph.isLoading ? (
          <LoadingPanel title={t(language, isCanvas ? "canvas.title" : "graph.deep.title")} />
        ) : graph.data?.ok === false ? (
          <OperationResult result={graph.data} />
        ) : isCanvas ? (
          <LazyPanel language={language} resetKey="knowledge-canvas">
            <ConnectedCanvas key={workspace} graph={graph.data} language={language} refresh={graph.refetch} />
          </LazyPanel>
        ) : (
          <LazyPanel language={language} resetKey="brain-graph">
            <DigitalBrainExplorer data={graph.data?.data ?? graph.data} />
          </LazyPanel>
        )
      ) : (
        <>
          <button
            type="button"
            className="memory-map-entry"
            data-testid="open-connections-map"
            onClick={() => selectView("graph")}
          >
            <Share2 className="h-4 w-4" aria-hidden="true" />
            <span className="memory-map-entry-copy">
              <strong>{t(language, "brain.graph.open")}</strong>
              <small>{t(language, "brain.graph.openHint")}</small>
            </span>
          </button>
          <button
            type="button"
            className="memory-map-entry"
            data-testid="open-knowledge-canvas"
            onClick={() => selectView("canvas")}
          >
            <Frame className="h-4 w-4" aria-hidden="true" />
            <span className="memory-map-entry-copy">
              <strong>{t(language, "canvas.open")}</strong>
              <small>{t(language, "canvas.openHint")}</small>
            </span>
          </button>
        </>
      )}
    </div>
  );
}

function normalizeBrainView(tab?: string): BrainView {
  if (tab === "canvas") return "canvas";
  if (tab === "graph" || tab === "knowledge-graph") return "graph";
  if (tab === "memory" || tab === "relationships" || tab === "provenance" || tab === "sources" || tab === "portability" || tab === "care") return "memory";
  return "knowledge";
}

function CoverageMeter({ language, data }: { language: Language; data: Record<string, unknown> | undefined }) {
  const total = Math.max(0, Math.round(Number(data?.total_nodes) || 0));
  const covered = Math.max(0, Math.round(Number(data?.nodes_with_provenance) || 0));
  if (!total) {
    return (
      <div className="brain-layer-meter">
        <span>{t(language, "graph.coverage")}</span>
        <strong>{t(language, "graph.coverage.empty")}</strong>
      </div>
    );
  }
  const detail = t(language, "graph.coverage.detail", { covered: fmtNumber(covered), total: fmtNumber(total) });
  return (
    <div className="brain-layer-meter" title={detail}>
      <span>{t(language, "graph.coverage")}</span>
      <strong>{t(language, "graph.coverage.value", { covered: fmtNumber(covered), total: fmtNumber(total) })}</strong>
      <small>{detail}</small>
    </div>
  );
}

export function viewLabel(language: Language, view: BrainView) {
  if (view === "canvas") return t(language, "canvas.title");
  if (view === "graph") return t(language, "brain.tab.graph");
  const labelKey = tabs.find((item) => item.id === view)?.labelKey;
  return labelKey ? t(language, labelKey) : t(language, "brain.title");
}

function HybridSearch({ onOpenGraphNode }: { onOpenGraphNode: (nodeId: string) => void }) {
  const language = useAppStore((state) => state.language);
  const [query, setQuery] = React.useState("");
  const [multiHop, setMultiHop] = React.useState(false);
  const [newestFirst, setNewestFirst] = React.useState(false);
  const [filters, setFilters] = React.useState(EMPTY_SEARCH_FILTERS);
  const search = useMutation({
    mutationFn: (submitted: { query: string; filters: typeof filters; newestFirst: boolean; multiHop: boolean }) => {
      const { query, filters, newestFirst, multiHop } = submitted;
      const body = searchFilterBody(filters);
      const sortBy: SearchSortBy | undefined = newestFirst ? "newest" : body ? "relevance" : undefined;
      const extra: [] | [NonNullable<typeof body>] = body ? [body] : [];
      return multiHop
        ? latticeApi.hybridSearchGraphRag(query, 12, sortBy, ...extra)
        : latticeApi.hybridSearch(query, undefined, sortBy, ...extra);
    },
  });
  const submitSearch = () => search.mutate({ query, filters, newestFirst, multiHop });
  const submitted = search.variables;
  const canSearch = Boolean(query.trim()) && !isReversedRange(filters);
  return (
    <Card>
      <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-2">
        <div>
          <CardTitle className="flex items-center gap-2"><Search className="h-4 w-4" /> {t(language, "brain.search.title")}</CardTitle>
          <CardDescription>{t(language, "brain.search.detail")}</CardDescription>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            size="sm"
            variant={newestFirst ? "default" : "outline"}
            aria-pressed={newestFirst}
            data-testid="toggle-newest-search"
            title={t(language, "brain.search.newestHint")}
            onClick={() => setNewestFirst((prev) => !prev)}
          >
            {t(language, "brain.search.newest")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant={multiHop ? "default" : "outline"}
            aria-pressed={multiHop}
            data-testid="toggle-multihop-search"
            onClick={() => setMultiHop((prev) => !prev)}
          >
            <Sparkles className="h-3.5 w-3.5 mr-1" aria-hidden="true" />
            {t(language, "brain.search.multiHop")}
          </Button>
        </div>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="flex flex-col gap-2 sm:flex-row">
          <Input placeholder={t(language, "brain.search.placeholder")} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && canSearch && submitSearch()} />
          <Button onClick={submitSearch} disabled={!canSearch || search.isPending}>{t(language, "brain.search.cta")}</Button>
        </div>
        <SearchFilters language={language} value={filters} onChange={setFilters} />
        {search.isPending ? <p role="status" className="text-sm text-muted-foreground">{t(language, "ui.loading")}</p> : null}
        {search.data && submitted ? (
          <DataPanel title={t(language, "brain.search.results")} result={search.data}>
            {(data) => (
              <div className="space-y-3">
                {submitted.multiHop ? (
                  <MultiHopSynthesisView
                    language={language}
                    data={data as Record<string, unknown>}
                    onSelectNode={(nodeId) => onOpenGraphNode(nodeId)}
                  />
                ) : null}
                <SearchResults language={language} data={data as Record<string, unknown>} query={submitted.query} saveFilters={savedSearchFilters(submitted.filters, submitted.newestFirst, submitted.multiHop)} />
              </div>
            )}
          </DataPanel>
        ) : null}
      </CardContent>
    </Card>
  );
}

function UnifiedMemoryPanel() {
  const qc = useQueryClient();
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const [recallQuery, setRecallQuery] = React.useState("");
  const [importArtifact, setImportArtifact] = React.useState("");
  const [expandedSection, setExpandedSection] = React.useState<"recall" | "sources" | "backup" | null>("recall");

  const manager = useQuery({ queryKey: ["memoryManager"], queryFn: latticeApi.memoryManager });
  const provenance = useQuery({ queryKey: ["provenance"], queryFn: () => latticeApi.graphProvenance(80) });
  const port = useQuery({ queryKey: ["portability"], queryFn: latticeApi.graphPortability });
  const recall = useMutation({ mutationFn: () => latticeApi.memoryRecall(recallQuery, 25) });
  const importMutation = useMutation({
    mutationFn: async () => {
      try {
        return await latticeApi.graphImport(JSON.parse(importArtifact), true);
      } catch (err) {
        return { ok: false, status: 0, data: {}, source: "unavailable" as const, error: err instanceof Error ? err.message : String(err) };
      }
    },
    onSuccess: () => qc.invalidateQueries({ queryKey: ["portability"] }),
  });

  const managerData = isRecord((manager.data as Record<string, unknown>)?.data) ? (manager.data as Record<string, unknown>).data as Record<string, unknown> : {};
  const portData = isRecord((port.data as Record<string, unknown>)?.data) ? (port.data as Record<string, unknown>).data as Record<string, unknown> : {};
  const portStorage = isRecord(portData.storage) ? portData.storage : {};
  const usage = isRecord(managerData.usage) ? managerData.usage : {};

  const toggle = (section: "recall" | "sources" | "backup") =>
    setExpandedSection((prev) => (prev === section ? null : section));

  return (
    <div className="memory-workspace">
      <div className="memory-overview">
        <MemoryStageHeader language={language} />
        <Card>
          <CardContent className="py-4">
            <StatGrid stats={mode === "basic" ? [
              { label: t(language, "brain.stats.sources"), value: usage.sources ?? 0 },
              { label: t(language, "brain.stats.items"), value: usage.total_items ?? 0 },
              { label: t(language, "brain.stats.savedWhere"), value: t(language, "brain.stats.savedWhere.local") },
              {
                label: t(language, "brain.stats.exportable"),
                value: t(language, port.data?.ok ? "brain.stats.exportable.yes" : "brain.stats.exportable.unknown"),
              },
            ] : [
              { label: t(language, "brain.stats.sources"), value: usage.sources ?? 0 },
              { label: t(language, "brain.stats.items"), value: usage.total_items ?? 0 },
              { label: t(language, "brain.stats.format"), value: portData.graph_schema_version || portData.schema_version || "–" },
              { label: t(language, "brain.stats.storage"), value: portStorage.engine || "–" },
            ]} />
          </CardContent>
        </Card>

        <SelfModelPanel />
      </div>
      <MemoryListPanel />
      <div className="memory-inspector">

        <Card>
          <CardHeader
            className="cursor-pointer select-none"
            onClick={() => toggle("recall")}
          >
            <CardTitle className="flex items-center gap-2">
              <Sparkles className="h-4 w-4" />
              {t(language, "brain.memory.recall.title")}
              <span className="ml-auto text-xs text-muted-foreground">{expandedSection === "recall" ? "▲" : "▼"}</span>
            </CardTitle>
            <CardDescription>{t(language, "brain.memory.recall.detail")}</CardDescription>
          </CardHeader>
          {expandedSection === "recall" && (
            <CardContent className="space-y-3">
              <div className="flex flex-col gap-2 sm:flex-row">
                <Input
                  value={recallQuery}
                  onChange={(e) => setRecallQuery(e.target.value)}
                  onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && recallQuery.trim() && recall.mutate()}
                  placeholder={t(language, "brain.memory.recall.placeholder")}
                />
                <Button disabled={!recallQuery.trim() || recall.isPending} onClick={() => recall.mutate()}>{t(language, "brain.memory.recall.action")}</Button>
              </div>
              {mode !== "basic" && (
                <div className="flex flex-wrap gap-2">
                  <ActionButton label={t(language, "brain.memory.compact")} action={() => latticeApi.memoryCompact()} />
                  <ActionButton label={t(language, "brain.memory.rebuildVector")} action={() => latticeApi.memoryRebuild()} />
                </div>
              )}
              {recall.data ? <OperationResult result={recall.data} successLabel={t(language, "brain.memory.recall.completed")} /> : null}
            </CardContent>
          )}
        </Card>

        <Card>
          <CardHeader
            className="cursor-pointer select-none"
            onClick={() => toggle("sources")}
          >
            <CardTitle className="flex items-center gap-2">
              <Layers3 className="h-4 w-4" />
              {t(language, "brain.sources.title")}
              <span className="ml-auto text-xs text-muted-foreground">{expandedSection === "sources" ? "▲" : "▼"}</span>
            </CardTitle>
            <CardDescription>{t(language, "brain.sources.detail")}</CardDescription>
          </CardHeader>
          {expandedSection === "sources" && (
            <CardContent className="space-y-3">
              {provenance.isLoading ? (
                <LoadingPanel title={t(language, "brain.sources.loading")} />
              ) : (
                <SourceProvenanceList
                  items={
                    isRecord((provenance.data as Record<string, unknown>)?.data)
                      ? ((provenance.data as Record<string, unknown>).data as Record<string, unknown>).items || (provenance.data as Record<string, unknown>).data
                      : provenance.data
                  }
                  limit={10}
                />
              )}
            </CardContent>
          )}
        </Card>

        <Card>
          <CardHeader
            className="cursor-pointer select-none"
            onClick={() => toggle("backup")}
          >
            <CardTitle className="flex items-center gap-2">
              <DatabaseBackup className="h-4 w-4" />
              {t(language, "brain.portability.title")}
              <span className="ml-auto text-xs text-muted-foreground">{expandedSection === "backup" ? "▲" : "▼"}</span>
            </CardTitle>
            <CardDescription>{t(language, "brain.portability.detail")}</CardDescription>
          </CardHeader>
          {expandedSection === "backup" && (
            <CardContent className="space-y-3">
              <div className="flex flex-wrap gap-2">
                <ActionButton label={t(language, "brain.portability.export")} action={() => latticeApi.graphExport()} />
                <ActionButton label={t(language, "brain.portability.backup")} action={() => latticeApi.graphBackup()} />
              </div>
              <Textarea
                value={importArtifact}
                onChange={(e) => setImportArtifact(e.target.value)}
                placeholder={t(language, "brain.portability.importPlaceholder")}
              />
              <Button
                variant="outline"
                disabled={!importArtifact.trim() || importMutation.isPending}
                onClick={() => importMutation.mutate()}
              >
                {t(language, "brain.portability.previewImport")}
              </Button>
              {importMutation.data ? <OperationResult result={importMutation.data} successLabel={t(language, "brain.portability.importCompleted")} /> : null}
            </CardContent>
          )}
        </Card>

      </div>
      <div className="memory-governance">
        <LazyPanel language={language} resetKey="brain-governance">
          <BrainGovernanceHub language={language} />
        </LazyPanel>
      </div>
    </div>
  );
}

export function SourceProvenanceList({ items, limit = 8 }: { items: unknown; limit?: number }) {
  const language = useAppStore((state) => state.language);
  const rows = asArray<Record<string, unknown>>(items).slice(0, limit);
  if (!rows.length) return <EmptyState title={t(language, "brain.sources.empty")} detail={t(language, "brain.sources.emptyDetail")} />;
  return (
    <div className="grid gap-2">
      {rows.map((item, index) => {
        const tierKey = `brain.memoryTier.${String(item.id || "")}`;
        const tierLabel = t(language, tierKey);
        const title = tierLabel !== tierKey
          ? tierLabel
          : String(item.title || item.label || item.source_title || item.filename || item.path || item.source || t(language, "brain.sources.fallback", { index: index + 1 }));
        const path = String(item.path || item.source_path || item.source || item.conversation_id || "");
        const type = sourceType(item, language);
        const created = sourceCreatedAt(item);
        return (
          <div key={String(item.id || item.source_id || title)} className="rounded-lg border border-border bg-background/55 p-3">
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div>
                <div className="font-medium">{title}</div>
                <div className="mt-1 text-xs text-muted-foreground">
                  {type} · {created || t(language, "brain.sources.createdUnknown")}
                </div>
              </div>
              <Badge variant="muted">{t(language, path ? "brain.sources.inspectable" : "brain.sources.missingProvenance")}</Badge>
            </div>
            {path ? (
              <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <span className="break-all">{path}</span>
                <Button variant="outline" size="sm" onClick={() => void navigator.clipboard?.writeText(path)}>{t(language, "brain.sources.copy")}</Button>
              </div>
            ) : (
              <p className="mt-2 text-xs text-muted-foreground">{t(language, "brain.sources.legacyMissing")}</p>
            )}
          </div>
        );
      })}
    </div>
  );
}
