import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { GraduationCap, Plus, SlidersHorizontal, Undo2 } from "lucide-react";
import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";
import { CreateTaskSpecForm, TaskSpecStudio } from "./TaughtTaskStudio";

export type TaughtTask = {
  spec_id: string;
  title: string;
  skill_name: string;
  active_revision?: number | null;
  latest_revision: number;
};

type Outcome = { ok: boolean; detail: string };

export function TaughtTasks({ language }: { language: Language }) {
  const qc = useQueryClient();
  const specs = useQuery({ queryKey: ["taskSpecs"], queryFn: latticeApi.taskSpecs });
  const [outcomes, setOutcomes] = React.useState<Record<string, Outcome>>({});
  const [showCreate, setShowCreate] = React.useState(false);
  const [openSpecId, setOpenSpecId] = React.useState<string | null>(null);
  const rollback = useMutation({
    mutationFn: (specId: string) => latticeApi.rollbackTaskSpec(specId),
    onSuccess: async (result, specId) => {
      setOutcomes((prev) => ({ ...prev, [specId]: { ok: result.ok, detail: result.error || String(result.status) } }));
      await qc.invalidateQueries({ queryKey: ["taskSpecs"] });
    },
  });
  const tasks = asArray<TaughtTask>((specs.data?.data as Record<string, unknown> | undefined)?.task_specs);

  return (
    <Card data-testid="taught-tasks">
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <CardTitle className="flex items-center gap-2">
            <GraduationCap className="h-4 w-4" /> {t(language, "act.taught.title")}
          </CardTitle>
          <Button
            size="sm"
            variant="outline"
            type="button"
            data-testid="taught-task-new-toggle"
            onClick={() => setShowCreate((prev) => !prev)}
            className="h-8 text-xs"
          >
            <Plus className="mr-1 h-3.5 w-3.5" />
            {showCreate ? t(language, "act.taught.closeStudio") : t(language, "act.taught.newTask")}
          </Button>
        </div>
        <CardDescription>{t(language, "act.taught.subtitle")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {showCreate ? (
          <CreateTaskSpecForm
            language={language}
            onCreated={(createdId) => {
              setShowCreate(false);
              if (createdId) setOpenSpecId(createdId);
            }}
          />
        ) : null}
        {tasks.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t(language, "act.taught.empty")}</p>
        ) : (
          <ul className="flex flex-col gap-3">
            {tasks.map((task) => {
              const active = task.active_revision ?? null;
              const outcome = outcomes[task.spec_id];
              const busy = rollback.isPending && rollback.variables === task.spec_id;
              const isOpen = openSpecId === task.spec_id;
              return (
                <li key={task.spec_id} className="rounded-xl border border-border bg-card p-3 space-y-2" data-testid="taught-task">
                  <div className="flex items-start justify-between gap-2">
                    <p className="min-w-0 truncate text-sm font-semibold" title={task.title}>{task.title}</p>
                    <Badge variant={active === null ? "muted" : "success"} className="shrink-0 text-[10px]">
                      {active === null
                        ? t(language, "act.taught.draft", { revision: task.latest_revision })
                        : t(language, "act.taught.active", { revision: active })}
                    </Badge>
                  </div>
                  <p className="font-mono text-xs text-muted-foreground">{`skill.${task.skill_name}`}</p>
                  <div className="flex flex-wrap gap-2">
                    <Button
                      size="sm"
                      variant="outline"
                      type="button"
                      data-testid={`taught-task-manage-${task.spec_id}`}
                      onClick={() => setOpenSpecId(isOpen ? null : task.spec_id)}
                      className="h-8 text-xs"
                    >
                      <SlidersHorizontal className="mr-1 h-3.5 w-3.5" />
                      {isOpen ? t(language, "act.taught.closeStudio") : t(language, "act.taught.manage")}
                    </Button>
                    {active === null ? null : (
                      <Button size="sm" variant="outline" disabled={rollback.isPending} onClick={() => rollback.mutate(task.spec_id)} className="h-8 text-xs">
                        <Undo2 className="mr-1 h-3.5 w-3.5" />
                        {busy ? t(language, "act.taught.rollingBack") : t(language, "act.taught.rollback")}
                      </Button>
                    )}
                  </div>
                  {outcome ? (
                    <p role="status" className={outcome.ok ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
                      {outcome.ok ? t(language, "act.taught.rolledBack") : t(language, "act.taught.rollbackFailed", { detail: outcome.detail })}
                    </p>
                  ) : null}
                  {isOpen ? <TaskSpecStudio specId={task.spec_id} language={language} /> : null}
                </li>
              );
            })}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}
