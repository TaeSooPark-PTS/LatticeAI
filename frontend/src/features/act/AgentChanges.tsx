import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Undo2 } from "lucide-react";

import { latticeApi, type AgentChange, type ChangeDecision } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t, type Language } from "@/i18n";
import { StepProof } from "./StepProof";

function Changed({ run, language }: { run: AgentChange; language: Language }) {
  const done = run.outside.map((step) => {
    const name = t(language, `act.changes.tool.${step.tool}`);
    return step.app ? `${name} (${step.app})` : name;
  });
  return (
    <ul className="list-disc space-y-1 pl-5 text-xs text-muted-foreground">
      {run.files.map((file) => (
        <li key={file.path} className="break-all">
          {file.path} · {t(language, file.left ? "act.changes.left" : file.created ? "act.changes.created" : "act.changes.edited")}
        </li>
      ))}
      {done.length ? <li>{t(language, "act.changes.outside", { actions: done.join(", ") })}</li> : null}
    </ul>
  );
}

export function AgentChanges({ language }: { language: Language }) {
  const qc = useQueryClient();
  const changes = useQuery({ queryKey: ["agentChanges"], queryFn: latticeApi.agentChanges });
  const decide = useMutation({
    mutationFn: ({ run, decision }: { run: AgentChange; decision: ChangeDecision }) =>
      latticeApi.decideAgentChange(run.run_id, decision),
    onSettled: () => qc.invalidateQueries({ queryKey: ["agentChanges"] }),
  });
  const runs = changes.data?.data.runs ?? [];
  const failed = decide.data && !decide.data.ok ? decide.data : null;
  return (
    <Card data-testid="agent-changes">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Undo2 className="h-4 w-4" /> {t(language, "act.changes.title")}
        </CardTitle>
        <CardDescription>{t(language, "act.changes.subtitle")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {changes.data && !changes.data.ok ? (
          <p role="alert" className="text-sm text-destructive">{t(language, "act.changes.unavailable")}</p>
        ) : runs.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t(language, "act.changes.empty")}</p>
        ) : null}
        <ul className="flex flex-col gap-3">
          {runs.map((run) => {
            const decision: ChangeDecision | null = run.can_undo ? "undo" : run.can_redo ? "redo" : run.needs_review ? "accept" : null;
            return (
              <li key={run.run_id} className="space-y-2 rounded-xl border border-border bg-card p-3">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <p className="min-w-0 flex-1 break-words text-sm font-semibold">{run.request}</p>
                  <Badge variant={run.needs_review ? "warning" : "muted"} className="text-[10px]">
                    {t(language, `act.changes.state.${run.state}`)}
                  </Badge>
                </div>
                {run.reason ? <p className="text-xs">{t(language, `act.changes.reason.${run.reason}`)}</p> : null}
                <Changed run={run} language={language} />
                <StepProof load={() => latticeApi.agentChangeProof(run.run_id)} name={run.run_id} language={language} />
                {decision ? (
                  <Button size="sm" variant="outline" type="button" disabled={decide.isPending} onClick={() => decide.mutate({ run, decision })}>
                    {t(language, `act.changes.${decision}`)}
                  </Button>
                ) : null}
              </li>
            );
          })}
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
