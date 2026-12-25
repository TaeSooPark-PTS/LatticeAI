import { localMinute } from "@/lib/storedTime";
import * as React from "react";
import { useQuery } from "@tanstack/react-query";

import { decisionsApi, type Decision } from "@/api/decisions";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import { OutcomeForm } from "./OutcomeForm";
import { amount, Problem, problemOf, useLanguage } from "./parts";

const STATUS = { open: "muted", due: "warning", reviewed: "success", replaced: "muted" } as const;

function Result({ decision }: { decision: Decision }) {
  const language = useLanguage();
  const result = decision.comparison;
  if (!result) return null;
  const target = decision.body.expected.target;
  const isDay = target?.kind === "day";
  const unit = target && "unit" in target ? String(target.unit) : "";
  const difference = result.difference_percent
    ? t(language, "decisions.result.percent", { difference: amount(result.difference!, unit), percent: result.difference_percent })
    : isDay ? t(language, "decisions.result.days", { difference: result.difference! }) : result.difference && amount(result.difference, unit);
  const note = decision.outcomes.at(-1)?.report.note;
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Badge variant={result.came_true ? "success" : "danger"}>
        {t(language, result.came_true ? "decisions.result.true" : "decisions.result.false")}
      </Badge>
      {difference ? <span>{t(language, "decisions.result.difference", { difference })}</span> : null}
      {note ? <span className="text-muted-foreground">{note}</span> : null}
    </div>
  );
}

function Evidence({ decision }: { decision: Decision }) {
  const language = useLanguage();
  const loaded = useQuery({
    queryKey: ["decisions", decision.decision_id],
    queryFn: () => decisionsApi.load(decision.decision_id),
  });
  if (decision.evidence.length === 0) {
    return <p className="text-muted-foreground">{t(language, "decisions.evidence.none")}</p>;
  }
  const now = loaded.data?.data?.evidence_now ?? [];
  return (
    <div className="flex flex-col gap-2">
      <Problem text={problemOf(loaded.data, t(language, "decisions.failed"))} />
      <ul aria-label={t(language, "decisions.evidence")} className="flex flex-col gap-2">
        {decision.evidence.map((pin, index) => (
          <li key={pin.node_id} className="rounded-md border border-border p-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="font-medium">{pin.hidden ? t(language, "decisions.evidence.hidden") : pin.title}</span>
              {now[index] ? (
                <Badge variant={now[index] === "same" ? "success" : "warning"}>{t(language, `decisions.evidence.${now[index]}`)}</Badge>
              ) : null}
            </div>
            <p className="text-xs text-muted-foreground">
              {t(language, "decisions.evidence.at", { when: localMinute(pin.pinned_at) })}
              {pin.outdated ? ` ${t(language, "decisions.evidence.outdated")}` : ""}
            </p>
            {pin.excerpt ? <p className="max-h-32 overflow-auto whitespace-pre-wrap">{pin.excerpt}</p> : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function DecisionCard({ decision, onReplace }: { decision: Decision; onReplace: (decision: Decision) => void }) {
  const language = useLanguage();
  const [open, setOpen] = React.useState(false);
  const { body } = decision;
  const { target } = body.expected;
  const live = decision.mine && decision.status !== "replaced";
  return (
    <li className="flex flex-col gap-2 rounded-md border border-border p-3 text-sm" data-testid="decision">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="font-medium">{body.title}</h3>
        <Badge variant={STATUS[decision.status]}>{t(language, `decisions.status.${decision.status}`)}</Badge>
        {decision.mine ? null : <span className="text-xs text-muted-foreground">{t(language, "decisions.by", { owner: decision.owner })}</span>}
      </div>
      {decision.intact ? null : <Problem text={t(language, "decisions.damaged")} />}
      <p>{t(language, "decisions.choice", { choice: body.options[body.chosen]! })}</p>
      <p>{t(language, "decisions.expectation", { statement: body.expected.statement, probability: body.expected.probability })}</p>
      <p className="text-xs text-muted-foreground">{t(language, "decisions.reviewOn", { day: decision.review_on })}</p>
      <Result decision={decision} />
      {open ? (
        <>
          {body.reason ? <p>{t(language, "decisions.reason", { reason: body.reason })}</p> : null}
          {target ? (
            <p>{t(language, "decisions.target", { text: target.text, comparator: t(language, `decisions.form.comparator.${target.comparator}`) })}</p>
          ) : null}
          {body.assumptions.length > 0 ? (
            <div>
              <p className="text-xs text-muted-foreground">{t(language, "decisions.assumptions")}</p>
              <ul className="list-disc pl-5">
                {body.assumptions.map((assumption, index) => (
                  <li key={index} className={decision.comparison?.wrong_assumptions.includes(index) ? "text-destructive line-through" : ""}>{assumption}</li>
                ))}
              </ul>
            </div>
          ) : null}
          <Evidence decision={decision} />
        </>
      ) : null}
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
          {t(language, open ? "decisions.hide" : "decisions.details")}
        </Button>
        {live ? <Button size="sm" variant="ghost" onClick={() => onReplace(decision)}>{t(language, "decisions.replace")}</Button> : null}
      </div>
      {live && (open || decision.status === "due") ? <OutcomeForm decision={decision} /> : null}
    </li>
  );
}
