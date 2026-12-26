import * as React from "react";
import "@/i18n/canvas";
import "./canvas.css";
import type { CanvasBoards, CanvasSources, SegmentRef } from "@/api/canvas";
import { t, type Language } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { Board, isSegmentRef, linkId, makeCard, MAX_CARDS, parseBoard, type Card } from "./board";
import { contentOf, gridCards, linksBetween, readSourceGraph } from "./boardSources";
import { CanvasController } from "./CanvasController";
import { StaleCards } from "./StaleCards";
import { BoardSyncNotice } from "./BoardSyncNotice";
import { PassagePicker } from "./PassagePicker";
import { describeCard, type CanvasCopy, type CardViews } from "./drawBoard";
import { useBoardSync } from "./useBoardSync";
import { useCardViews } from "./useCardViews";

export const SAVE_DELAY_MS = 500;
const RESULT_LIMIT = 12;
const NO_SOURCES: CanvasSources = {};
const NO_VIEWS: CardViews = { segments: new Map(), media: new Map() };
const EMPTY_REF = { document_id: "", revision: "", segment_id: "" };

export const storageKey = (workspace: string | null) => `lattice.canvas.${workspace ?? "local"}`;

function readBoard(workspace: string | null): { board: Board; damaged: boolean } {
  try {
    const key = storageKey(workspace);
    const text = localStorage.getItem(key);
    const board = text === null ? new Board() : parseBoard(text);
    if (board) return { board, damaged: false };
    localStorage.setItem(`${key}.damaged`, text!);
  } catch {
    return { board: new Board(), damaged: true };
  }
  return { board: new Board(), damaged: true };
}

function copyFor(language: Language): CanvasCopy {
  const keys = ["node", "segment", "media", "current", "superseded", "missing", "pending"] as const;
  return Object.fromEntries(keys.map((key) => [key, t(language, `canvas.card.${key}`)])) as CanvasCopy;
}

export default function KnowledgeCanvas({ graph, language, sources = NO_SOURCES, boards, refresh }: {
  graph: unknown;
  language: Language;
  sources?: CanvasSources;
  boards?: CanvasBoards;
  refresh?: () => void;
}) {
  const workspace = useAppStore((state) => state.workspaceId);
  const theme = useAppStore((state) => state.theme);
  const palette = useAppStore((state) => state.paletteRevision);
  const surface = React.useRef<HTMLCanvasElement>(null);
  const controller = React.useRef<CanvasController | null>(null);
  const [{ board, damaged }, setLoaded] = React.useState(() => readBoard(workspace));
  const [revision, advance] = React.useReducer((value: number) => value + 1, 0);
  const dirty = React.useRef(false);
  const [, selected] = React.useReducer((value: number) => value + 1, 0);
  const [supported, setSupported] = React.useState(true);
  const [notice, setNotice] = React.useState(damaged ? "canvas.notice.damaged" : "");
  const [query, setQuery] = React.useState("");
  const [reference, setReference] = React.useState(EMPTY_REF);
  const [views, setViews] = React.useState(NO_VIEWS);
  const source = React.useMemo(() => readSourceGraph(graph), [graph]);
  const copy = React.useMemo(() => copyFor(language), [language]);

  const adopt = React.useCallback((next: Board, text: string) => {
    dirty.current = false;
    setLoaded({ board: next, damaged: false });
    try {
      localStorage.setItem(storageKey(workspace), text);
      setNotice("");
      return true;
    } catch {
      setNotice("canvas.notice.full");
      return false;
    }
  }, [workspace]);
  const { state: syncState, resolve, stored } = useBoardSync({
    boards, storage: storageKey(workspace), name: t(language, "canvas.title"), board, damaged, revision, adopt,
  });

  const save = React.useCallback(() => {
    if (!dirty.current) return;
    dirty.current = false;
    try {
      localStorage.setItem(storageKey(workspace), board.serialize());
      stored(true);
      setNotice("canvas.notice.saved");
    } catch {
      stored(false);
      setNotice("canvas.notice.full");
    }
  }, [board, stored, workspace]);
  const showViews = React.useCallback((next: CardViews) => {
    setViews({ ...next });
    controller.current?.show(next);
  }, []);
  const [epoch, setEpoch] = React.useState(0);
  const sourceFailed = useCardViews(board, revision, sources, showViews, epoch);
  const reread = React.useRef(refresh);
  reread.current = refresh;
  const sourcesChanged = React.useCallback((version: number) => {
    setEpoch(version);
    reread.current?.();
  }, []);

  React.useEffect(() => {
    const edited = () => {
      dirty.current = true;
      advance();
    };
    try {
      const next = new CanvasController(surface.current!, board, copyFor(language), { selected, edited });
      controller.current = next;
      return () => {
        next.dispose();
        controller.current = null;
      };
    } catch {
      setSupported(false);
      return undefined;
    }
  }, [board]);

  React.useEffect(() => {
    controller.current?.restyle(copy);
  }, [copy, theme, palette]);

  React.useEffect(() => {
    const timer = window.setTimeout(save, SAVE_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [revision, save]);

  React.useEffect(() => {
    window.addEventListener("pagehide", save);
    return () => {
      window.removeEventListener("pagehide", save);
      save();
    };
  }, [save]);

  const needle = query.trim().toLowerCase();
  const matches = React.useMemo(() => source.nodes.filter((node) => (
    !needle || `${node.label} ${node.summary}`.toLowerCase().includes(needle)
  )), [source, needle]);
  const onBoard = needle
    ? [...board.cards.values()].filter((card) => {
      const text = describeCard(card, views, copy);
      return `${text.title} ${text.detail}`.toLowerCase().includes(needle);
    }).slice(0, RESULT_LIMIT)
    : [];

  if (!supported) return <p role="status">{t(language, "canvas.unsupported")}</p>;

  const add = (nodes: typeof source.nodes) => {
    const view = controller.current!;
    const present = new Set(board.cards.keys());
    const contents = nodes.map(contentOf).filter((content) => !present.has(makeCard(content, 0, 0).id));
    const added = board.add(contents.length ? gridCards(contents, view.center()) : [], linksBetween(source.nodes, source.edges));
    view.edited();
    setNotice(added < contents.length ? "canvas.notice.limit" : "canvas.notice.added");
    if (added > 1) view.fit();
  };
  const placePassage = (ref: SegmentRef) => {
    const [card] = gridCards([{ kind: "segment", ref }], controller.current!.center());
    board.add([card!]);
    controller.current!.edited();
    controller.current!.focus(card!.id);
  };
  const addReference = (event: React.FormEvent) => {
    event.preventDefault();
    const ref = {
      document_id: reference.document_id.trim(),
      revision: reference.revision.trim(),
      segment_id: reference.segment_id.trim(),
    };
    if (!isSegmentRef(ref)) return;
    placePassage(ref);
    setReference(EMPTY_REF);
  };
  const current = (card: Card) => {
    const { content } = card;
    const node = content.kind === "node" ? source.nodes.find((one) => one.id === content.nodeId) : undefined;
    const now = node && contentOf(node);
    return now && JSON.stringify(now) !== JSON.stringify(content) ? now : null;
  };
  const rewrite = (id: string) => {
    const now = current(board.cards.get(id)!);
    if (!now) return;
    board.rewrite(id, now);
    controller.current!.edited();
  };
  const history = (step: "undo" | "redo") => {
    board[step]();
    controller.current!.edited();
  };
  const chosen = [...controller.current?.selection ?? []];
  const [first, second] = chosen;
  const pair = chosen.length === 2;
  const picked = chosen.length === 1 ? board.cards.get(first!)?.content : undefined;
  const documentId = picked?.kind === "node" ? picked.nodeId : picked?.kind === "segment" ? picked.ref.document_id : null;
  const run = (action: (view: CanvasController) => void) => () => action(controller.current!);

  return (
    <div className="knowledge-canvas" data-testid="knowledge-canvas">
      <div className="studio-row" role="toolbar" aria-label={t(language, "canvas.toolbar")}>
        <button type="button" onClick={run((view) => view.zoom(1.25))}>{t(language, "canvas.zoomIn")}</button>
        <button type="button" onClick={run((view) => view.zoom(0.8))}>{t(language, "canvas.zoomOut")}</button>
        <button type="button" onClick={run((view) => view.fit())}>{t(language, "canvas.fit")}</button>
        <button type="button" disabled={!board.canUndo} onClick={() => history("undo")}>{t(language, "canvas.undo")}</button>
        <button type="button" disabled={!board.canRedo} onClick={() => history("redo")}>{t(language, "canvas.redo")}</button>
        <button
          type="button"
          disabled={!pair}
          onClick={() => {
            board.connect(first!, second!);
            controller.current!.edited();
          }}
        >
          {t(language, pair && board.links.has(linkId(first!, second!)) ? "canvas.disconnect" : "canvas.connect")}
        </button>
        <button type="button" disabled={!chosen.length} onClick={run((view) => view.removeSelected())}>
          {t(language, "canvas.remove", { count: chosen.length })}
        </button>
      </div>
      <canvas ref={surface} tabIndex={0} role="application" aria-label={t(language, "canvas.aria")} aria-describedby="canvas-help" />
      <p id="canvas-help">{t(language, "canvas.help")}</p>
      <p role="status">
        {t(language, "canvas.count", { cards: board.cards.size, links: board.links.size, limit: MAX_CARDS })}
        {notice ? ` ${t(language, notice)}` : ""}
        {sourceFailed ? ` ${t(language, "canvas.notice.sources")}` : ""}
      </p>
      <BoardSyncNotice state={syncState} language={language} resolve={resolve} />
      {refresh ? (
        <StaleCards
          language={language}
          cards={board.cards}
          workspace={workspace}
          nameOf={(card) => describeCard(card, views, copy).title}
          fresh={(card) => current(card) !== null}
          show={(id) => controller.current!.focus(id)}
          rewrite={rewrite}
          changed={sourcesChanged}
        />
      ) : null}
      {documentId && sources.passages ? (
        <PassagePicker key={documentId} documentId={documentId} language={language} load={sources.passages} place={placePassage} />
      ) : null}
      <div className="studio-row">
        <input
          type="search"
          value={query}
          placeholder={t(language, "canvas.search")}
          aria-label={t(language, "canvas.search")}
          onChange={(event) => setQuery(event.target.value)}
        />
        <button type="button" disabled={!matches.length} onClick={() => add(matches)}>
          {t(language, "canvas.addAll", { count: matches.length })}
        </button>
        {matches.slice(0, RESULT_LIMIT).map((node) => (
          <button key={node.id} type="button" onClick={() => add([node])}>{t(language, "canvas.addOne", { name: node.label })}</button>
        ))}
      </div>
      {onBoard.length ? (
        <div className="studio-row">
          {onBoard.map((card) => (
            <button key={card.id} type="button" onClick={run((view) => view.focus(card.id))}>
              {t(language, "canvas.goTo", { name: describeCard(card, views, copy).title })}
            </button>
          ))}
        </div>
      ) : null}
      <form className="studio-row" onSubmit={addReference}>
        {(["document_id", "revision", "segment_id"] as const).map((field) => (
          <input
            key={field}
            value={reference[field]}
            maxLength={400}
            placeholder={t(language, `canvas.ref.${field}`)}
            aria-label={t(language, `canvas.ref.${field}`)}
            onChange={(event) => setReference({ ...reference, [field]: event.target.value })}
          />
        ))}
        <button type="submit">{t(language, "canvas.ref.add")}</button>
      </form>
    </div>
  );
}
