import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Repeat } from "lucide-react";

import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { ProcedureSteps, type ProcedureStep } from "@/features/review/LearnedProcedureSteps";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";

type Learned = {
  procedure_id: string;
  title: string;
  status: "active" | "paused";
  usable: boolean;
  steps: ProcedureStep[];
  uses: number;
  stops: number;
  saved_llm_calls: number;
};

export function LearnedProcedures({ language }: { language: Language }) {
  const qc = useQueryClient();
  const learned = useQuery({ queryKey: ["learnedProcedures"], queryFn: latticeApi.learnedProcedures });
  const change = useMutation({
    mutationFn: (row: Learned) => latticeApi.switchProcedure(row.procedure_id, row.status === "active" ? "pause" : "resume"),
    onSettled: () => qc.invalidateQueries({ queryKey: ["learnedProcedures"] }),
  });
  const rows = asArray<Learned>((learned.data?.data as Record<string, unknown> | undefined)?.procedures);
  const failed = change.data && !change.data.ok ? change.data : null;
  return (
    <Card data-testid="learned-procedures">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Repeat className="h-4 w-4" /> {t(language, "act.learned.title")}
        </CardTitle>
        <CardDescription>{t(language, "act.learned.subtitle")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {learned.data && !learned.data.ok ? (
          <p role="alert" className="text-sm text-destructive">{t(language, "act.learned.unavailable")}</p>
        ) : rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t(language, "act.learned.empty")}</p>
        ) : null}
        <ul className="flex flex-col gap-3">
          {rows.map((row) => (
            <li key={row.procedure_id} className="space-y-2 rounded-xl border border-border bg-card p-3">
              <div className="flex flex-wrap items-start justify-between gap-2">
                <p className="min-w-0 flex-1 break-words text-sm font-semibold">{row.title}</p>
                <Badge variant={row.usable && row.status === "active" ? "success" : "muted"} className="text-[10px]">
                  {t(language, row.usable ? `act.learned.status.${row.status}` : "act.learned.status.changed")}
                </Badge>
              </div>
              <p className="text-xs text-muted-foreground">
                {t(language, "act.learned.used", { uses: row.uses, saved: row.saved_llm_calls, stops: row.stops })}
              </p>
              <details className="text-xs">
                <summary className="cursor-pointer text-muted-foreground">{t(language, "act.learned.steps")}</summary>
                <ProcedureSteps steps={row.steps} />
              </details>
              {row.usable || row.status === "active" ? (
                <Button size="sm" variant="outline" type="button" disabled={change.isPending} onClick={() => change.mutate(row)}>
                  {t(language, row.status === "active" ? "act.learned.pause" : "act.learned.resume")}
                </Button>
              ) : null}
            </li>
          ))}
        </ul>
        {failed ? (
          <p role="alert" className="text-xs text-destructive">
            {t(language, "act.taught.actionFailed", { detail: failed.error || String(failed.status) })}
          </p>
        ) : null}
      </CardContent>
    </Card>
  );
}
