import { localDay } from "@/lib/storedTime";
import "@/i18n/studio";
import { cycleQuality } from "../shell/useSpatialLayout";
import { openSpatialGraph } from "../spatial/navigation";
import * as React from "react";
import "@/i18n/brain";
import { useQuery } from "@tanstack/react-query";
import {
  ArrowDownUp,
  Bot,
  Box,
  Command,
  CornerDownLeft,
  Database,
  FileSearch,
  MessageCircle,
  Search,
  Sunrise,
  Workflow,
} from "lucide-react";
import { collectionHref } from "@/api/collections";
import { useCollections } from "@/features/search/useCollections";
import { latticeApi, type SearchSortBy } from "@/api/client";
import { asArray } from "@/lib/utils";
import { useFocusTrap } from "@/lib/useFocusTrap";
import { t, type Language } from "@/i18n";
import { commandRoutes } from "@/routes";
import { LEGACY_CONVERSATION_ID } from "@/features/brain/library/searchResults";
import { navigateHash } from "@/features/brain/navigation";
import { useAppStore } from "@/store/appStore";

type PaletteItem = {
  id: string;
  group: "spatial" | "proactive" | "pages" | "knowledge" | "conversation" | "automation" | "collections";
  title: string;
  detail?: string;
  icon: React.ReactNode;
  target: string;
  focusNodeId?: string;
  conversationId?: string;
  spatial?: "graph" | "export" | "cycle" | "muse";
  action?: "open-briefing" | "toggle-language" | "toggle-graph-view";
};

type SearchGroup = { kind: string; items: Record<string, unknown>[] };

const PAGE_ENTRIES = commandRoutes.map((entry) => {
  const Icon = entry.icon;
  return { ...entry, icon: <Icon className="h-4 w-4" /> as React.ReactNode };
});

function useDebounced(value: string, delayMs: number) {
  const [debounced, setDebounced] = React.useState(value);
  React.useEffect(() => {
    const timer = window.setTimeout(() => setDebounced(value), delayMs);
    return () => window.clearTimeout(timer);
  }, [value, delayMs]);
  return debounced;
}

export function CommandPalette({ language, initialOpen = false }: { language: Language; initialOpen?: boolean }) {
  const [open, setOpen] = React.useState(initialOpen);
  const [query, setQuery] = React.useState("");
  const [sortBy, setSortBy] = React.useState<SearchSortBy>("relevance");
  const [activeIndex, setActiveIndex] = React.useState(0);
  const inputRef = React.useRef<HTMLInputElement>(null);
  const debouncedQuery = useDebounced(query.trim(), 220);

  React.useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setOpen((value) => !value);
      }
    };
    const onOpenEvent = () => setOpen(true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("lattice:open-command", onOpenEvent);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("lattice:open-command", onOpenEvent);
    };
  }, []);

  React.useEffect(() => {
    if (open) {
      setQuery("");
      setActiveIndex(0);
      window.setTimeout(() => inputRef.current?.focus(), 0);
    }
  }, [open]);

  const searchQ = useQuery({
    queryKey: ["commandSearch", debouncedQuery, sortBy],
    queryFn: () =>
      sortBy === "newest"
        ? latticeApi.commandSearch(debouncedQuery, 8, "newest")
        : latticeApi.commandSearch(debouncedQuery),
    enabled: open && debouncedQuery.length > 0,
  });

  const briefingQ = useQuery({
    queryKey: ["commandBriefing"],
    queryFn: latticeApi.commandBriefing,
    enabled: open,
    staleTime: 60_000,
  });

  const pinnedQ = useCollections(open);

  const items = React.useMemo<PaletteItem[]>(() => {
    const needle = query.trim().toLowerCase();

    const proactive: PaletteItem[] = [];
    if (!needle && briefingQ.data?.ok) {
      const briefing = (briefingQ.data.data || {}) as Record<string, unknown>;
      const sections = (briefing.sections || {}) as Record<string, unknown>;
      const review = (sections.review || {}) as Record<string, unknown>;
      const suggestions = (sections.suggestions || {}) as Record<string, unknown>;
      const suggestionCount = Number(suggestions.count ?? 0) || 0;
      const pendingCount = Number(review.pending ?? 0) || 0;
      proactive.push({
        id: "proactive-briefing",
        group: "proactive",
        title: t(language, "command.proactive.briefing"),
        detail: suggestionCount > 0 ? t(language, "command.proactive.suggestions", { count: suggestionCount }) : undefined,
        icon: <Sunrise className="h-4 w-4" />,
        target: "/brain",
        action: "open-briefing",
      });
      proactive.push({
        id: "proactive-review",
        group: "proactive",
        title: t(language, "command.proactive.review"),
        detail: pendingCount > 0 ? t(language, "command.proactive.pending", { count: pendingCount }) : undefined,
        icon: <FileSearch className="h-4 w-4" />,
        target: "/act/review",
      });
      proactive.push({
        id: "proactive-ask",
        group: "proactive",
        title: t(language, "briefing.action.askBrain"),
        icon: <MessageCircle className="h-4 w-4" />,
        target: "/brain",
      });
      proactive.push({
        id: "proactive-graph",
        group: "proactive",
        title: t(language, "command.action.openGraph"),
        icon: <Database className="h-4 w-4" />,
        target: "/knowledge-graph",
      });
      proactive.push({
        id: "proactive-graph-view",
        group: "proactive",
        title: t(language, "command.action.toggleGraphView"),
        icon: <Box className="h-4 w-4" />,
        target: "/knowledge-graph",
        action: "toggle-graph-view",
      });
      proactive.push({
        id: "proactive-language",
        group: "proactive",
        title: t(language, "command.action.toggleLanguage"),
        icon: <Workflow className="h-4 w-4" />,
        target: "",
        action: "toggle-language",
      });
    }
    const pages: PaletteItem[] = PAGE_ENTRIES.map((entry) => ({
      id: entry.id,
      group: "pages" as const,
      title: t(language, entry.labelKey),
      icon: entry.icon,
      target: entry.target,
    })).filter((entry) => !needle || entry.title.toLowerCase().includes(needle));

    const groups = asArray<SearchGroup>((searchQ.data?.data as Record<string, unknown> | undefined)?.groups);
    const remote: PaletteItem[] = [];
    for (const group of groups) {
      for (const raw of asArray<Record<string, unknown>>(group.items)) {
        if (group.kind === "knowledge") {
          const rawId = typeof raw.id === "string" && raw.id ? raw.id : "";
          remote.push({
            id: `kg-${String(raw.id ?? remote.length)}`,
            group: "knowledge",
            title: String(raw.title || raw.id || ""),
            detail: String(raw.summary || raw.type || ""),
            icon: <Database className="h-4 w-4" />,
            target: "/knowledge-graph",
            focusNodeId: rawId || undefined,
          });
        } else if (group.kind === "conversation") {
          const conversationId = String(raw.conversation_id || LEGACY_CONVERSATION_ID);
          remote.push({
            id: `conv-${remote.length}-${conversationId}`,
            group: "conversation",
            title: String(raw.snippet || ""),
            detail: localDay(String(raw.timestamp || "")),
            icon: <MessageCircle className="h-4 w-4" />,
            target: "/brain",
            conversationId,
          });
        } else if (group.kind === "automation") {
          remote.push({
            id: `wf-${String(raw.id ?? remote.length)}`,
            group: "automation",
            title: String(raw.name || ""),
            detail: raw.enabled ? t(language, "command.automation.enabled") : t(language, "command.automation.draft"),
            icon: <Bot className="h-4 w-4" />,
            target: "/act/workflows",
          });
        }
      }
    }
    const pins: PaletteItem[] = (pinnedQ.data?.data.collections ?? [])
      .filter((collection) => collection.pinned && collection.name.toLowerCase().includes(needle))
      .map((collection) => ({
        id: `collection-${collection.id}`,
        group: "collections",
        title: collection.name,
        icon: <Database className="h-4 w-4" />,
        target: collectionHref(collection.id),
      }));
    const studio = (["graph", "export", "cycle", "muse"] as const).map((spatial): PaletteItem => ({
      id: "studio-" + spatial, group: "spatial", spatial,
      title: t(language, `studio.${spatial}`), icon: <Box className="h-4 w-4" />, target: "/models",
    })).filter(item => item.title.toLowerCase().includes(needle));
    return [...proactive, ...pins, ...remote, ...pages, ...studio];
  }, [language, query, searchQ.data, briefingQ.data, pinnedQ.data]);

  React.useEffect(() => {
    setActiveIndex(0);
  }, [items.length, debouncedQuery]);

  const close = React.useCallback(() => setOpen(false), []);
  const trapRef = useFocusTrap<HTMLDivElement>(close, open);

  const activate = React.useCallback(
    (item: PaletteItem | undefined) => {
      if (!item) return;
      close();
      if (item.spatial === "cycle") return cycleQuality();
      if (item.spatial === "graph" || item.spatial === "export") return openSpatialGraph(item.spatial === "export");
      if (item.action === "toggle-language") {
        useAppStore.getState().setLanguage(language === "ko" ? "en" : "ko");
        return;
      }
      if (item.action === "toggle-graph-view") {
        const current = useAppStore.getState().graphViewMode;
        useAppStore.getState().setGraphViewMode(current === "3d" ? "2d" : "3d");
        navigateHash("/knowledge-graph");
        return;
      }
      if (item.focusNodeId) {
        useAppStore.getState().setFocusedGraphNodeId(item.focusNodeId);
      }
      if (item.conversationId) {
        useAppStore.getState().setPendingConversationId(item.conversationId);
      }
      if (item.action === "open-briefing") {
        useAppStore.getState().setBriefingRequested(true);
      }
      navigateHash(item.target);
    },
    [close, language],
  );

  const activeOptionRef = React.useRef<HTMLButtonElement>(null);
  const keyboardMoveRef = React.useRef(false);

  React.useEffect(() => {
    if (!keyboardMoveRef.current) return;
    keyboardMoveRef.current = false;
    activeOptionRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [activeIndex]);

  const onInputKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    keyboardMoveRef.current = event.key === "ArrowDown" || event.key === "ArrowUp";
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((index) => Math.min(index + 1, Math.max(items.length - 1, 0)));
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((index) => Math.max(index - 1, 0));
    } else if (event.key === "Enter") {
      event.preventDefault();
      activate(items[activeIndex]);
    }
  };

  if (!open) return null;

  const groupLabels: Record<PaletteItem["group"], string> = {
    spatial: t(language, "studio.title"),
    proactive: t(language, "command.proactive.title"),
    pages: t(language, "command.group.pages"),
    knowledge: t(language, "command.group.knowledge"),
    conversation: t(language, "command.group.conversation"),
    automation: t(language, "command.group.automation"),
    collections: t(language, "collections.pinned"),
  };

  let lastGroup: PaletteItem["group"] | null = null;

  return (
    <div
      className="command-palette-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div
        ref={trapRef}
        className="command-palette"
        role="dialog"
        data-kept
        aria-modal="true"
        aria-label={t(language, "command.title")}
        data-testid="command-palette"
      >
        <div className="command-palette-input">
          <Search className="h-4 w-4" aria-hidden="true" />
          <input
            ref={inputRef}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={onInputKeyDown}
            placeholder={t(language, "command.placeholder")}
            aria-label={t(language, "command.title")}
            autoComplete="off"
            spellCheck={false}
          />
          <button
            type="button"
            className={`command-palette-sort-btn ${sortBy === "newest" ? "is-newest" : ""}`}
            data-testid="command-sort-toggle"
            aria-pressed={sortBy === "newest"}
            aria-label={t(language, "command.sort.aria")}
            onClick={() => setSortBy((prev) => (prev === "newest" ? "relevance" : "newest"))}
          >
            <ArrowDownUp className="h-3 w-3" aria-hidden="true" />
            <span>{t(language, sortBy === "newest" ? "command.sort.newest" : "command.sort.relevance")}</span>
          </button>
          <span className="command-palette-hint" aria-hidden="true">
            <Command className="h-3 w-3" />
            {t(language, "command.shortcutKey")}
          </span>
        </div>
        <div className="command-palette-results" role="listbox" aria-label={t(language, "command.results")}>
          {searchQ.isFetching ? (
            <p className="command-palette-note">{t(language, "command.searching")}</p>
          ) : null}
          {items.length === 0 && !searchQ.isFetching ? (
            <p className="command-palette-note">{t(language, "command.empty")}</p>
          ) : null}
          {items.map((item, index) => {
            const header = item.group !== lastGroup ? (
              <p key={`h-${item.group}`} className="command-palette-group">{groupLabels[item.group]}</p>
            ) : null;
            lastGroup = item.group;
            return (
              <React.Fragment key={item.id}>
                {header}
                <button
                  ref={index === activeIndex ? activeOptionRef : undefined}
                  type="button"
                  role="option"
                  aria-selected={index === activeIndex}
                  className={`command-palette-item ${index === activeIndex ? "is-active" : ""}`}
                  onMouseEnter={() => setActiveIndex(index)}
                  onClick={() => activate(item)}
                >
                  {item.icon}
                  <span className="command-palette-item-title">{item.title}</span>
                  {item.detail ? <span className="command-palette-item-detail">{item.detail}</span> : null}
                  {index === activeIndex ? <CornerDownLeft className="h-3.5 w-3.5" aria-hidden="true" /> : null}
                </button>
              </React.Fragment>
            );
          })}
        </div>
        <p className="command-palette-footer">{t(language, "command.footer")}</p>
      </div>
    </div>
  );
}
