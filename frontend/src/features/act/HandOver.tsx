import * as React from "react";
import { useMutation, useQuery } from "@tanstack/react-query";

import { workflowRunsApi } from "@/api/workflowRuns";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";

export function HandOver({ runId, holder, language, onDone }: {
  runId: string;
  holder: string | null;
  language: Language;
  onDone: () => void;
}) {
  const [picked, setPicked] = React.useState("");
  const agents = useQuery({ queryKey: ["handoffAgents"], queryFn: workflowRunsApi.agents });
  const choices = (agents.data?.data.agents ?? []).filter((agent) => agent.enabled && agent.id !== holder);
  const agent = choices.find((choice) => choice.id === picked) ?? choices[0];
  const handOver = useMutation({
    mutationFn: (id: string) => workflowRunsApi.handOver(runId, id),
    onSettled: onDone,
  });
  const taken = handOver.data?.ok ? handOver.data.data : null;
  const failed = handOver.isError || (handOver.data && !taken);
  return (
    <details className="rounded-md border border-border p-2.5 text-sm">
      <summary className="cursor-pointer font-medium">{t(language, "act.handoff.title")}</summary>
      <p className="mt-2 text-muted-foreground">{t(language, "act.handoff.detail")}</p>
      <div className="mt-2 flex flex-wrap items-end gap-2">
        <label className="grid gap-1 text-xs text-muted-foreground">
          {t(language, "act.handoff.agent")}
          <select
            className="h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground"
            value={agent?.id ?? ""}
            onChange={(event) => setPicked(event.target.value)}
          >
            {choices.map((choice) => <option key={choice.id} value={choice.id}>{choice.name}</option>)}
          </select>
        </label>
        <Button
          size="sm"
          variant="outline"
          disabled={!agent || handOver.isPending}
          onClick={() => handOver.mutate(agent!.id)}
        >
          {t(language, "act.handoff.submit")}
        </Button>
      </div>
      <p role="status" className="mt-2">
        {taken ? t(language, "act.handoff.done", { completed: taken.completed.length, remaining: taken.remaining.length }) : ""}
      </p>
      {failed ? <p role="alert" className="text-destructive">{handOver.data?.error || t(language, "act.handoff.failed")}</p> : null}
    </details>
  );
}
