import * as React from "react";
import type { StaleCopy } from "@/api/references";
import { useStaleCopies } from "@/features/references/useStaleCopies";
import { t, type Language } from "@/i18n";
import "@/i18n/references";
import type { Card } from "./board";

const SHOWN = 12;
const BOARD_ID = "main";
const EVERYWHERE = "all:";

export function StaleCards({ language, cards, workspace, nameOf, fresh, show, rewrite, changed }: {
  language: Language;
  cards: ReadonlyMap<string, Card>;
  workspace: string | null;
  nameOf: (card: Card) => string;
  fresh: (card: Card) => boolean;
  show: (id: string) => void;
  rewrite: (id: string) => void;
  changed: (version: number) => void;
}) {
  const { found, failed, keep } = useStaleCopies();
  const version = found?.version;
  React.useEffect(() => {
    if (version !== undefined) changed(version);
  }, [changed, version]);
  const stale = (found?.references ?? []).flatMap((copy) => {
    const mine = copy.derived_kind === "canvas" && copy.derived_id === BOARD_ID && (workspace ? copy.workspace === workspace : copy.workspace.startsWith(EVERYWHERE));
    const card = mine ? cards.get(copy.place) : undefined;
    return card ? [{ card, copy }] : [];
  });
  if (!stale.length) return null;
  const update = (card: Card, copy: StaleCopy) => {
    rewrite(card.id);
    void keep(copy);
  };
  return (
    <section aria-label={t(language, "references.title")} data-testid="canvas-stale">
      <p role="status">{t(language, "references.cards", { count: stale.length })}</p>
      {failed ? <p role="alert">{t(language, "references.failed")}</p> : null}
      {stale.slice(0, SHOWN).map(({ card, copy }) => {
        const name = nameOf(card);
        return (
          <div key={card.id} className="studio-row">
            <button type="button" onClick={() => show(card.id)}>{t(language, "references.goTo", { name })}</button>
            {fresh(card) ? (
              <button type="button" aria-label={t(language, "references.updateOne", { name })} onClick={() => update(card, copy)}>
                {t(language, "references.update")}
              </button>
            ) : null}
            <button type="button" aria-label={t(language, "references.keepCard", { name })} onClick={() => void keep(copy)}>
              {t(language, "references.keep")}
            </button>
          </div>
        );
      })}
    </section>
  );
}
