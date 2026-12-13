import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Layers, Play, Square } from "lucide-react";

import { get, post } from "@/api/base";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Textarea } from "@/components/ui/textarea";
import { t, type Language } from "@/i18n";
import { BlackboardView, type MultiAgentRunView } from "./BlackboardView";
import { useRunStream } from "./useRunStream";

const FIVE_ROLES = ["researcher", "planner", "builder", "reviewer", "verifier"] as const;

export function MultiAgentPanel({ language }: { language: Language }) {
  const qc = useQueryClient();
  const [source, setSource] = React.useState("");
  const [goal, setGoal] = React.useState("");
  const [selectedRoles, setSelectedRoles] = React.useState<string[]>([...FIVE_ROLES]);
  const [activeRunId, setActiveRunId] = React.useState<string | null>(null);

  const runsQuery = useQuery({
    queryKey: ["multiAgentRuns"],
    queryFn: () => get<{ runs: MultiAgentRunView[] }>("/agents/api/multi-agent/runs", { runs: [] }),
  });

  const streamUrl = activeRunId ? `/agents/api/multi-agent/runs/${encodeURIComponent(activeRunId)}/events` : null;
  const stream = useRunStream(streamUrl);

  const startMutation = useMutation({
    mutationFn: () =>
      post<{ run_id?: string; run?: MultiAgentRunView }>(
        "/agents/api/multi-agent/run",
        { goal: goal.trim(), source_text: source.trim(), roles: selectedRoles },
        {},
      ),
    onSuccess: (res) => {
      if (res.ok) {
        const nextId = res.data.run_id ?? res.data.run?.run_id ?? null;
        setActiveRunId(nextId);
        void qc.invalidateQueries({ queryKey: ["multiAgentRuns"] });
      }
    },
  });

  const stopMutation = useMutation({
    mutationFn: (id: string) => post(`/agents/api/multi-agent/runs/${encodeURIComponent(id)}/stop`, {}, {}),
    onSuccess: () => void qc.invalidateQueries({ queryKey: ["multiAgentRuns"] }),
  });

  const toggleRole = (role: string) => {
    setSelectedRoles((prev) =>
      prev.includes(role)
        ? (prev.length > 1 ? prev.filter((item) => item !== role) : prev)
        : [...prev, role],
    );
  };

  const runs = runsQuery.data?.data?.runs || [];
  const runSnapshot = (stream.latest?.run ?? stream.latest) as Partial<MultiAgentRunView> | null;
  const streamedRun = runSnapshot?.run_id === activeRunId && Array.isArray(runSnapshot.roles)
    ? runSnapshot as MultiAgentRunView
    : null;
  const displayedRun =
    streamedRun || runs.find((item) => item.run_id === activeRunId) || runs[0] || null;

  return (
    <Card data-testid="multi-agent-panel">
      <CardHeader>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <CardTitle className="flex items-center gap-2">
            <Layers className="h-4 w-4" /> {t(language, "act.multiAgent.title")}
          </CardTitle>
          <Badge variant={stream.connected ? "success" : "muted"}>
            {t(language, stream.connected ? "act.dag.streamLive" : "act.dag.streamIdle")}
          </Badge>
        </div>
        <CardDescription>{t(language, "act.multiAgent.description")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <Textarea
          aria-label={t(language, "act.multiAgent.goalPlaceholder")}
          placeholder={t(language, "act.multiAgent.goalPlaceholder")}
          value={goal}
          onChange={(e) => setGoal(e.target.value)}
        />
        <Textarea
          aria-label={t(language, "act.multiAgent.source")}
          placeholder={t(language, "act.multiAgent.source")}
          value={source}
          onChange={(e) => setSource(e.target.value)}
        />
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="text-xs text-muted-foreground">{t(language, "act.multiAgent.roles")}:</span>
          {FIVE_ROLES.map((role) => {
            const active = selectedRoles.includes(role);
            return (
              <Button
                key={role}
                size="sm"
                variant={active ? "default" : "outline"}
                onClick={() => toggleRole(role)}
              >
                {role}
              </Button>
            );
          })}
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            disabled={!goal.trim() || startMutation.isPending}
            onClick={() => startMutation.mutate()}
          >
            <Play className="h-4 w-4" /> {t(language, "act.multiAgent.start")}
          </Button>
          {displayedRun && (displayedRun.status === "running" || displayedRun.status === "pending" || displayedRun.status === "queued") ? (
            <Button
              variant="outline"
              disabled={stopMutation.isPending}
              onClick={() => stopMutation.mutate(displayedRun.run_id)}
            >
              <Square className="h-4 w-4" /> {t(language, "act.multiAgent.stop")}
            </Button>
          ) : null}
        </div>

        {displayedRun ? (
          <BlackboardView run={displayedRun} language={language} />
        ) : (
          <p className="text-xs text-muted-foreground">{t(language, "act.multiAgent.empty")}</p>
        )}
      </CardContent>
    </Card>
  );
}
export default MultiAgentPanel;
