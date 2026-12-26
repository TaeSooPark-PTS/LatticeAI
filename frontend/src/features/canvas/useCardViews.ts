import * as React from "react";
import type { CanvasSources, MediaView, SegmentView } from "@/api/canvas";
import { cardId, type Board } from "./board";
import type { CardViews } from "./drawBoard";

const BATCH = 200;

function batches<T>(items: T[]): T[][] {
  return Array.from({ length: Math.ceil(items.length / BATCH) }, (_, index) => items.slice(index * BATCH, (index + 1) * BATCH));
}

function loadImage(url: string): Promise<HTMLImageElement | null> {
  return new Promise((resolve) => {
    const image = new Image();
    image.onload = () => resolve(image);
    image.onerror = () => resolve(null);
    image.src = url;
  });
}

export function useCardViews(board: Board, revision: number, sources: CanvasSources, changed: (views: CardViews) => void, epoch = 0) {
  const asked = React.useRef(new Set<string>());
  const seen = React.useRef(epoch);
  const views = React.useRef({
    segments: new Map<string, SegmentView>(),
    media: new Map<string, MediaView & { image: HTMLImageElement | null }>(),
  });
  const [failed, setFailed] = React.useState(false);
  const alive = React.useRef(true);

  React.useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  React.useEffect(() => {
    if (seen.current !== epoch) asked.current.clear();
    seen.current = epoch;
    const fresh = [...board.cards.values()].filter((card) => !asked.current.has(card.id));
    const publish = () => {
      if (alive.current) changed(views.current);
    };
    const refuse = () => {
      if (alive.current) setFailed(true);
    };
    const { segments, media } = sources;
    if (segments) {
      const refs = fresh.flatMap((card) => (card.content.kind === "segment" ? [card.content.ref] : []));
      refs.forEach((ref) => asked.current.add(cardId({ kind: "segment", ref })));
      for (const batch of batches(refs)) {
        segments(batch).then((found) => {
          for (const view of found) views.current.segments.set(cardId({ kind: "segment", ref: view.ref }), view);
          publish();
        }).catch(refuse);
      }
    }
    if (media) {
      const ids = fresh.flatMap((card) => (card.content.kind === "media" ? [card.content.assetId] : []));
      const idOf = (assetId: string) => cardId({ kind: "media", assetId, title: "" });
      ids.forEach((assetId) => asked.current.add(idOf(assetId)));
      for (const batch of batches(ids)) {
        media(batch).then(async (found) => {
          await Promise.all(found.map(async (view) => {
            const image = view.thumbnail_url ? await loadImage(view.thumbnail_url) : null;
            views.current.media.set(idOf(view.asset_id), { ...view, image });
          }));
          publish();
        }).catch(refuse);
      }
    }
  }, [board, revision, sources, changed, epoch]);

  return failed;
}
