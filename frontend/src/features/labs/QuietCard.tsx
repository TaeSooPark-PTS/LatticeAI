import * as React from "react";
import { useQueryClient } from "@tanstack/react-query";
import { latticeApi } from "@/api/client";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { askLab } from "./labs";

const MINUTE_MS = 60_000;
const REMEMBERED = 180;
const FRESH_MS = 5 * MINUTE_MS;

type Minute = { minute: number; inputs: number; switches: number };
type Card = { number: number; id: string; kind: string };
type Considered = { card: Card | null };

const cards: Record<string, string> = { review: "/review", suggestions: "/brain" };

function useMinutes() {
  const minutes = React.useRef<Minute[]>([]);
  React.useEffect(() => {
    const count = (what: "inputs" | "switches") => () => {
      const minute = Math.floor(Date.now() / MINUTE_MS);
      let now = minutes.current.at(-1);
      if (now?.minute !== minute) {
        now = { minute, inputs: 0, switches: 0 };
        minutes.current = [...minutes.current, now].slice(-REMEMBERED);
      }
      now[what] += 1;
    };
    const input = count("inputs");
    const change = count("switches");
    window.addEventListener("keydown", input, true);
    window.addEventListener("pointerdown", input, true);
    window.addEventListener("hashchange", change);
    window.addEventListener("blur", change);
    return () => {
      window.removeEventListener("keydown", input, true);
      window.removeEventListener("pointerdown", input, true);
      window.removeEventListener("hashchange", change);
      window.removeEventListener("blur", change);
    };
  }, []);
  return minutes;
}

export function QuietCard({ language }: { language: Language }) {
  const client = useQueryClient();
  const minutes = useMinutes();
  const [card, setCard] = React.useState<(Card & { count: number }) | null>(null);

  React.useEffect(() => {
    if (card) {
      const gone = window.setTimeout(() => setCard(null), MINUTE_MS);
      return () => window.clearTimeout(gone);
    }
    let left = false;
    const look = async () => {
      if (document.hidden || !document.hasFocus() || !minutes.current.length) return;
      const briefing = await client.fetchQuery({ queryKey: ["commandBriefing"], queryFn: latticeApi.commandBriefing, staleTime: FRESH_MS });
      const { review, suggestions } = ((briefing.ok && briefing.data.sections) || {}) as Record<string, { pending?: number; count?: number } | undefined>;
      const counts: Record<string, number> = { review: Number(review?.pending) || 0, suggestions: Number(suggestions?.count) || 0 };
      const candidates = Object.keys(cards).filter((kind) => counts[kind]).map((kind) => ({ id: kind, kind }));
      if (!candidates.length || left) return;
      const answer = await askLab<Considered>("ambient-proactive", "consider", { activity: minutes.current, candidates });
      if (!left && answer?.card) setCard({ ...answer.card, count: counts[answer.card.kind] ?? 0 });
    };
    const timer = window.setInterval(() => void look().catch(() => undefined), MINUTE_MS);
    return () => {
      left = true;
      window.clearInterval(timer);
    };
  }, [card, client, minutes]);

  if (!card) return null;
  const settle = (opened: boolean) => {
    setCard(null);
    void askLab("ambient-proactive", "answer", { number: card.number, opened });
    if (opened) window.location.hash = cards[card.kind] ?? "/brain";
  };
  return (
    <section className="labs-card" role="status" aria-label={t(language, "labs.quiet.name")}>
      <p>{t(language, `labs.quiet.${card.kind}`, { count: card.count })}</p>
      <div className="flex gap-2">
        <Button size="sm" variant="outline" onClick={() => settle(true)}>{t(language, "labs.quiet.open")}</Button>
        <Button size="sm" variant="ghost" onClick={() => settle(false)}>{t(language, "labs.quiet.later")}</Button>
      </div>
    </section>
  );
}
