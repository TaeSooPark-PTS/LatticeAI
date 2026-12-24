import * as React from "react";

import type { BranchOutcome } from "@/api/decisions";
import { t } from "@/i18n";
import { useLanguage } from "./parts";

function Table({ caption, columns, rows }: { caption: string; columns: string[]; rows: React.ReactNode[][] }) {
  const language = useLanguage();
  if (rows.length === 0) return null;
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-sm tabular-nums">
        <caption className="pb-1 text-left font-medium">{caption}</caption>
        <thead>
          <tr>
            {columns.map((column) => (
              <th key={column} scope="col" className="pr-4 text-left text-xs font-normal text-muted-foreground">
                {t(language, `decisions.branch.${column}`)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((cells, index) => (
            <tr key={index} className="border-t border-border">
              {cells.map((cell, at) => <td key={at} className="py-1 pr-4">{cell}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function amount(value: string, unit: string) {
  return `${value.replace(/^-?\d+/, (whole) => whole.replace(/\B(?=(\d{3})+$)/g, ","))} ${unit}`.trim();
}

export function BranchOutcomeView({ outcome }: { outcome: BranchOutcome }) {
  const language = useLanguage();
  const period = (start: string, end: string) => t(language, "decisions.branch.period", { start, end });
  const { assumed_false: wrong, affected, truncated } = outcome.impact;
  return (
    <div className="flex flex-col gap-4" data-testid="branch-outcome">
      <Table
        caption={t(language, "decisions.branch.effects")}
        columns={["name", "base", "changed", "difference"]}
        rows={outcome.effects.map((effect) => {
          const difference = amount(effect.difference, effect.unit);
          return [
            effect.name,
            amount(effect.base, effect.unit),
            amount(effect.changed, effect.unit),
            effect.percent && effect.difference !== "0"
              ? t(language, "decisions.branch.percent", { difference, percent: effect.percent })
              : difference,
          ];
        })}
      />
      <Table
        caption={t(language, "decisions.branch.schedule")}
        columns={["name", "base", "changed", "difference"]}
        rows={outcome.schedule.map((task) => [
          task.name,
          period(task.base_start, task.base_end),
          period(task.changed_start, task.changed_end),
          t(language, "decisions.branch.shift", { days: task.days }),
        ])}
      />
      {wrong.length > 0 ? (
        <div className="text-sm">
          <h4 className="font-medium">{t(language, "decisions.branch.impact")}</h4>
          {affected.length === 0 ? <p>{t(language, "decisions.branch.noImpact")}</p> : (
            <ul className="flex flex-col gap-1">
              {affected.map((item) => (
                <li key={item.node_id}>
                  {item.title} <span className="text-xs text-muted-foreground">{t(language, "decisions.branch.via", { steps: item.steps })}</span>
                </li>
              ))}
            </ul>
          )}
          {truncated ? <p className="text-xs text-muted-foreground">{t(language, "decisions.branch.more")}</p> : null}
        </div>
      ) : null}
    </div>
  );
}
