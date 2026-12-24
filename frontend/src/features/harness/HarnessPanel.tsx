import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { OctagonX, Play, ShieldCheck } from "lucide-react";
import { latticeApi } from "@/api/client";
import { pickLocalizedText } from "@/api/actionable";
import type { HarnessOutcomeFrame, HarnessRecord } from "@/api/harness";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Textarea } from "@/components/ui/textarea";
import { navigateHash } from "@/features/brain/navigation";
import { t } from "@/i18n";
import "@/i18n/harness";
import { useAppStore } from "@/store/appStore";
import { showActionableError } from "@/store/actionableErrorStore";
import { EngineTogglesCard } from "./EngineTogglesCard";
import { HarnessTimeline } from "./HarnessTimeline";
import { HARNESS_STATUS_KEY, loopNumbers, OUTCOME_STATUSES, outcomeTone } from "./harnessHelpers";
import { useHarnessStatus } from "./useHarnessStatus";

export function HarnessPanel() {
  const language = useAppStore((state) => state.language);
  const queryClient = useQueryClient();
  const status = useHarnessStatus();
  const [task, setTask] = React.useState("");
  const [records, setRecords] = React.useState<HarnessRecord[]>([]);
  const [outcome, setOutcome] = React.useState<HarnessOutcomeFrame | null>(null);
  const [running, setRunning] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const data = status.data?.data;
  const engaged = Boolean(data?.kill_switch.engaged);
  const kill = useMutation({
    mutationFn: (engage: boolean) =>
      latticeApi.harnessKill(engage, engage ? t(language, "harness.kill.reason") : undefined),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: HARNESS_STATUS_KEY }),
  });
  const start = async () => {
    setRecords([]);
    setOutcome(null);
    setError(null);
    setRunning(true);
    const result = await latticeApi.harnessRun(
      { task: task.trim() },
      {
        onRecord: (record) => setRecords((previous) => [...previous, record]),
        onOutcome: (frame) => setOutcome(frame),
      },
    );
    if (!result.ok) {
      if (result.actionable) {
        showActionableError(result.actionable, () => start());
      }
      setError(t(language, "harness.run.failed", { reason: result.error || String(result.status) }));
    }
    setRunning(false);
  };
  const result = outcome?.outcome;
  const staged = result?.staged || [];
  return (
    <div className="flex flex-col gap-4" data-testid="harness-panel">
      <Card>
        <CardHeader>
          <CardTitle className="flex flex-wrap items-center gap-2">
            <ShieldCheck className="h-4 w-4" aria-hidden="true" />
            {t(language, "harness.title")}
            <Badge variant={engaged ? "danger" : "success"} data-testid="harness-kill-indicator">
              {t(language, engaged ? "harness.kill.engaged" : "harness.kill.clear")}
            </Badge>
          </CardTitle>
          <CardDescription>{t(language, "harness.description")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <Button
            variant={engaged ? "outline" : "destructive"}
            disabled={kill.isPending || !data}
            onClick={() => kill.mutate(!engaged)}
          >
            <OctagonX className="h-4 w-4" aria-hidden="true" />
            {t(language, engaged ? "harness.kill.reset" : "harness.kill.engage")}
          </Button>
          {data ? (
            <div className="space-y-1 text-xs text-muted-foreground">
              <p>{t(language, "harness.tcc", { accessibility: data.tcc.accessibility, screen: data.tcc.screen_recording })}</p>
              {data.desktop_advice.length ? (
                <ul aria-label={t(language, "harness.advice")} className="m-0 list-none space-y-1 p-0">
                  {data.desktop_advice.map((advice) => <li key={advice.message}>{pickLocalizedText(advice.explanation, language) ?? advice.message}</li>)}
                </ul>
              ) : null}
              <p className="font-medium">{t(language, "harness.roles.title")}</p>
              <ul className="m-0 list-none space-y-1 p-0">
                {data.roles.map((role) => (
                  <li key={role.role} className="flex flex-wrap gap-2">
                    <span>{role.role}</span>
                    <Badge variant={role.running ? "success" : "muted"}>
                      {t(language, role.running ? "harness.role.running" : "harness.role.stopped")}
                    </Badge>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </CardContent>
      </Card>
      <EngineTogglesCard />
      <Card>
        <CardContent className="space-y-3 pt-6">
          <Textarea
            aria-label={t(language, "harness.run.label")}
            value={task}
            onChange={(event) => setTask(event.target.value)}
            placeholder={t(language, "harness.run.placeholder")}
          />
          {engaged ? <Badge variant="warning">{t(language, "harness.run.blocked")}</Badge> : null}
          <Button className="w-full" disabled={!task.trim() || running || engaged} onClick={() => void start()}>
            <Play className="h-4 w-4" aria-hidden="true" />
            {t(language, running ? "harness.run.running" : "harness.run.start")}
          </Button>
          {error ? <p role="alert" className="text-sm text-destructive">{error}</p> : null}
        </CardContent>
      </Card>
      <section className="space-y-2">
        <h2 className="text-sm font-semibold">{t(language, "harness.timeline.title")}</h2>
        <HarnessTimeline records={records} language={language} />
      </section>
      {outcome ? (
        <Card data-testid="harness-outcome">
          <CardHeader>
            <CardTitle className="flex flex-wrap items-center gap-2">
              {t(language, "harness.outcome.title")}
              {result && OUTCOME_STATUSES.includes(result.status) ? (
                <Badge variant={outcomeTone(result.status)}>{t(language, `harness.outcome.status.${result.status}`)}</Badge>
              ) : null}
            </CardTitle>
            <CardDescription>{t(language, "harness.outcome.loop", loopNumbers(outcome))}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            {result?.answer ? <p className="whitespace-pre-wrap text-sm">{result.answer}</p> : null}
            {outcome.error ? <p role="alert" className="text-sm text-destructive">{outcome.error}</p> : null}
            {staged.length ? (
              <div className="space-y-2" data-testid="harness-approvals">
                <p className="text-sm font-semibold">{t(language, "harness.approvals.title")}</p>
                <ul className="m-0 list-none space-y-1 p-0 text-sm">
                  {staged.map((item) => (
                    <li key={item.proposal_id}>{t(language, "harness.approvals.item", { tool: item.tool, id: item.proposal_id })}</li>
                  ))}
                </ul>
                <Button variant="outline" size="sm" onClick={() => navigateHash("/review")}>
                  {t(language, "harness.approvals.open")}
                </Button>
              </div>
            ) : null}
          </CardContent>
        </Card>
      ) : null}
    </div>
  );
}
