import "@/i18n/studio";
import { useQuery } from "@tanstack/react-query";
import { latticeApi } from "@/api/client";
import { t, type Language } from "@/i18n";
import { asArray } from "@/lib/utils";
import { StudioObject } from "../spatial/StudioObject";

export function WorkflowSpatialPreview({ language }: { language: Language }) {
  const workflows = useQuery({ queryKey: ["workflowRuns"], queryFn: latticeApi.workflowRuns, refetchInterval: 10000 });
  const statuses = asArray<{status: string}>(workflows.data?.data.runs).map(run => run.status);
  const waiting = statuses.some(value => /^(awaiting|waiting)_approval$/i.test(value));
  const state = waiting ? "waiting_approval" : statuses.includes("running") ? "running" : "idle";
  return <StudioObject asset="synapse-beacon" active={state !== "idle"} label={t(language, `studio.${state}`)} />;
}
