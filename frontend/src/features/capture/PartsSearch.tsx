import * as React from "react";
import "@/i18n/documentParts";
import { findClauses, findFormulas, type Clause, type FormulaMatch } from "@/api/documentParts";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";

type Answer =
  | { kind: "clauses"; certain: boolean; clauses: Clause[] }
  | { kind: "formulas"; matches: FormulaMatch[]; total: number; complete: boolean }
  | { kind: "error"; reason: string };

const CITATION = /(?:부칙\s*)?제\s*\d+\s*조.*$/;

async function search(text: string): Promise<Answer> {
  const start = text.search(CITATION);
  if (start >= 0) {
    const found = await findClauses(text.slice(start).replace(/\s+/g, ""), text.slice(0, start).trim());
    return found.ok
      ? { kind: "clauses", certain: found.data.certain, clauses: found.data.clauses }
      : { kind: "error", reason: found.error ?? "" };
  }
  const found = await findFormulas(text);
  return found.ok
    ? { kind: "formulas", ...found.data }
    : { kind: "error", reason: found.error ?? "" };
}

export function PartsSearch() {
  const language = useAppStore((state) => state.language);
  const [text, setText] = React.useState("");
  const [answer, setAnswer] = React.useState<Answer | null>(null);
  const latest = React.useRef(0);

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    const wanted = text.trim();
    if (!wanted) return;
    const turn = ++latest.current;
    const found = await search(wanted);
    if (turn === latest.current) setAnswer(found);
  };

  return (
    <div className="space-y-2">
      <form className="flex gap-2" onSubmit={submit}>
        <Input
          value={text}
          aria-label={t(language, "parts.search.label")}
          placeholder={t(language, "parts.search.placeholder")}
          onChange={(event) => setText(event.target.value)}
        />
        <Button type="submit" variant="outline">{t(language, "parts.search.go")}</Button>
      </form>
      {answer?.kind === "error" ? <p role="alert" className="text-sm">{t(language, "parts.error", { reason: answer.reason })}</p> : null}
      {answer?.kind === "clauses" ? (
        <div role="status" className="space-y-2 text-sm">
          {answer.certain ? null : <p>{t(language, answer.clauses.length ? "parts.search.unsure" : "parts.search.noClause")}</p>}
          {answer.clauses.map((clause) => (
            <article key={clause.id} className="rounded-md border border-border p-2">
              <strong>{clause.title}</strong>
              <p>{clause.text}</p>
            </article>
          ))}
        </div>
      ) : null}
      {answer?.kind === "formulas" ? (
        <div role="status" className="space-y-2 text-sm">
          <p>{t(language, "parts.search.formulas", { count: answer.total })}</p>
          {answer.complete ? null : <p>{t(language, "parts.search.incomplete")}</p>}
          {answer.matches.map((formula) => (
            <article key={formula.id} className="flex flex-wrap items-center gap-2 rounded-md border border-border p-2">
              <code className="break-all">{formula.latex}</code>
              <Badge variant="muted">{t(language, formula.matched.by === "meaning" ? "parts.search.byMeaning" : formula.matched.exact ? "parts.search.exact" : "parts.search.near")}</Badge>
              <span className="text-xs text-muted-foreground">{formula.meanings.map((entry) => `${entry.symbol}: ${entry.meaning}`).join(", ")}</span>
            </article>
          ))}
        </div>
      ) : null}
    </div>
  );
}
