import { useHold } from "@/lib/held";
import * as React from "react";
import "@/i18n/workspace";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarClock, GitBranch, ShieldCheck } from "lucide-react";
import type { Connection, Edge, Node } from "reactflow";
import { latticeApi } from "@/api/client";
import { LazyPanel } from "@/components/ErrorBoundary";
import { ActionButton, DataPanel, EmptyState, EntityList, OperationResult, StructuredView } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { AutomationSuggestions } from "@/features/act/AutomationSuggestions";
import { BrainEventTriggerForm } from "@/features/act/BrainEventTriggerForm";
import { InstalledAutomations } from "@/features/act/InstalledAutomations";
import { AgentChanges } from "@/features/act/AgentChanges";
import { ScreenMacros } from "@/features/screen/ScreenMacros";
import { LearnedProcedures } from "@/features/act/LearnedProcedures";
import { TaughtTasks } from "@/features/act/TaughtTasks";
import { StepInspectorDrawer } from "@/features/act/StepInspectorDrawer";
import { downloadJson, firstString } from "@/features/act/actHelpers";
import {
  computeDagLayout,
  serializeDagNodes,
  type DagNodeData,
  type DagWorkflowNode,
} from "@/features/act/dagLayout";
import { useRunStream } from "@/features/act/useRunStream";
import { useAppStore } from "@/store/appStore";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";

const WorkflowRunHistory = React.lazy(() =>
  import("./WorkflowRunHistory").then((module) => ({ default: module.WorkflowRunHistory })),
);

const WorkflowGraph = React.lazy(() =>
  import("./WorkflowGraph").then((module) => ({ default: module.WorkflowGraph })),
);

const WhatIfPanel = React.lazy(() =>
  import("./WhatIfPanel").then((module) => ({ default: module.WhatIfPanel })),
);

export function WorkflowsPanel() {
  const qc = useQueryClient();
  const mode = useAppStore((state) => state.mode);
  const language = useAppStore((state) => state.language);
  const defs = useQuery({ queryKey: ["workflowDefinitions"], queryFn: latticeApi.workflowDefinitions });
  const triggers = useQuery({ queryKey: ["workflowTriggers"], queryFn: latticeApi.workflowTriggers });
  const recipes = useQuery({ queryKey: ["automationRecipes"], queryFn: latticeApi.automationRecipes });
  const [name, setName] = React.useState(() => t(language, "act.workflow.defaultName"));
  const [importText, setImportText] = React.useState("");
  const create = useMutation({
    mutationFn: () => latticeApi.createWorkflow({
      name: name.trim() || t(language, "act.workflow.defaultName"),
      nodes: manualWorkflowNodes(language),
      metadata: { created_from: "desktop-act-ui" },
    }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["workflowDefinitions"] }),
  });
  const importWorkflow = useMutation({
    mutationFn: () => latticeApi.importWorkflow(JSON.parse(importText) as Record<string, unknown>),
    onSuccess: () => {
      setImportText("");
      qc.invalidateQueries({ queryKey: ["workflowDefinitions"] });
    },
  });
  const installRecipe = useMutation({
    mutationFn: ({ recipeId, enabled }: { recipeId: string; enabled: boolean }) => latticeApi.installAutomationRecipe(recipeId, enabled),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["workflowDefinitions"] }),
        qc.invalidateQueries({ queryKey: ["workflowTriggers"] }),
      ]);
    },
  });
  const workflows = asArray<Record<string, unknown>>((defs.data?.data as Record<string, unknown>)?.workflows);
  const [selectedWorkflowId, setSelectedWorkflowId] = React.useState<string>("");
  const activeWorkflow = workflows.find((w) => String(w.id || w.workflow_id) === selectedWorkflowId) || workflows[0];
  const activeWfId = activeWorkflow ? String(activeWorkflow.id || activeWorkflow.workflow_id) : "";
  const runHistory = useQuery({
    queryKey: ["workflowDefinitionRuns", activeWfId],
    queryFn: () => latticeApi.workflowDefinitionRuns(activeWfId),
    enabled: Boolean(activeWfId),
  });
  const activeRunId = runHistory.data?.data?.runs?.[0]?.id ?? null;
  const runStream = useRunStream(activeRunId ? `/workflows/api/runs/${encodeURIComponent(activeRunId)}/stream` : null);
  const [draftNodes, setDraftNodes] = React.useState<Array<Node<DagNodeData>>>([]);
  const [draftEdges, setDraftEdges] = React.useState<Edge[]>([]);
  const [edited, setEdited] = React.useState(false);
  useHold(edited);
  const [selectedStepId, setSelectedStepId] = React.useState<string | null>(null);

  React.useEffect(() => {
    const rawSteps = activeWorkflow && Array.isArray(activeWorkflow.nodes) && activeWorkflow.nodes.length > 0
      ? (activeWorkflow.nodes as DagWorkflowNode[])
      : workflows.slice(0, 12).map((workflow, index) => ({
          id: String(workflow.id || workflow.workflow_id || index),
          type: "tool",
          name: String(workflow.name || workflow.id || t(language, "act.workflow.fallbackName", { index: index + 1 })),
          next: workflows[index + 1] ? String(workflows[index + 1]!.id || workflows[index + 1]!.workflow_id || index + 1) : null,
        }));
    const layout = computeDagLayout(rawSteps);
    setDraftNodes(layout.nodes);
    setDraftEdges(layout.edges);
    setSelectedStepId(null);
    setEdited(false);
  }, [activeWfId, workflows.length, language]);

  const saveDag = useMutation({
    mutationFn: () =>
      latticeApi.updateWorkflow(activeWfId, {
        nodes: serializeDagNodes(draftNodes, draftEdges),
      }),
    onSuccess: (saved) => {
      if (saved.ok) setEdited(false);
      return qc.invalidateQueries({ queryKey: ["workflowDefinitions"] });
    },
  });

  const addDagStep = () => {
    setEdited(true);
    const nextIndex = draftNodes.length + 1;
    const id = `step-${nextIndex}`;
    const lastId = draftNodes.length > 0 ? draftNodes[draftNodes.length - 1]!.id : null;
    const raw: DagWorkflowNode[] = [
      ...draftNodes.map((n) => ({
        id: n.id,
        type: n.data.nodeType,
        name: n.data.label,
        next: n.id === lastId ? id : n.data.next,
        config: n.data.config,
      })),
      { id, type: "tool", name: id, next: null, config: {} },
    ];
    const layout = computeDagLayout(raw);
    setDraftNodes(layout.nodes);
    setDraftEdges(layout.edges);
    setSelectedStepId(id);
  };

  const applyStepPatch = (id: string, patch: Partial<DagNodeData>) => {
    setEdited(true);
    const raw: DagWorkflowNode[] = draftNodes.map((n) => {
      const merged = n.id === id ? { ...n.data, ...patch } : n.data;
      return { id: n.id, type: merged.nodeType, name: merged.label, next: merged.next, config: merged.config };
    });
    const layout = computeDagLayout(raw);
    setDraftNodes(layout.nodes);
    setDraftEdges(layout.edges);
  };

  const removeStep = (id: string) => {
    setEdited(true);
    const raw: DagWorkflowNode[] = draftNodes
      .filter((n) => n.id !== id)
      .map((n) => ({
        id: n.id,
        type: n.data.nodeType,
        name: n.data.label,
        next: n.data.next === id ? null : n.data.next,
        config: n.data.config,
      }));
    const layout = computeDagLayout(raw);
    setDraftNodes(layout.nodes);
    setDraftEdges(layout.edges);
    setSelectedStepId(null);
  };

  const handleConnect = (connection: Connection) => {
    if (!connection.source || !connection.target || connection.source === connection.target) return;
    applyStepPatch(connection.source, { next: connection.target });
  };

  const selectedNode = draftNodes.find((n) => n.id === selectedStepId) || null;
  const installedRecipes = new Map(
    workflows
      .filter((workflow) => {
        const metadata = (workflow.metadata || {}) as Record<string, unknown>;
        return metadata.created_from === "brain_automation_recipe" && metadata.recipe_id;
      })
      .map((workflow) => {
        const metadata = workflow.metadata as Record<string, unknown>;
        return [String(metadata.recipe_id), workflow] as [string, Record<string, unknown>];
      }),
  );
  return (
    <div className="flex flex-col gap-4">
      <AutomationSuggestions language={language} />
      <InstalledAutomations language={language} />
      <TaughtTasks language={language} />
      <AgentChanges language={language} />
      <LearnedProcedures language={language} />
      <ScreenMacros language={language} />
      <LazyPanel language={language} resetKey="whatif-simulator">
        <WhatIfPanel language={language} />
      </LazyPanel>
      <DataPanel title={t(language, "act.automation.title")} result={recipes.data}>
        {(data) => {
          const items = asArray<Record<string, unknown>>((data as Record<string, unknown>).recipes);
          return (
            <div className="flex flex-col sm:flex-row flex-wrap gap-3">
              {items.map((recipe) => {
                const id = String(recipe.id || "");
                const copy = (suffix: string, fallback: string) => {
                  const key = `act.recipe.${id}${suffix}`;
                  const value = t(language, key);
                  return value === key ? fallback : value;
                };
                const cadenceRaw = String(recipe.cadence || "");
                const cadenceKey = `act.cadence.${cadenceRaw}`;
                const cadence = t(language, cadenceKey);
                const consent = (recipe.consent || {}) as Record<string, unknown>;
                const creates = asArray<string>(recipe.creates);
                return (
                  <div key={id} className="rounded-lg border border-border bg-background/70 p-4">
                    <div className="flex items-start justify-between gap-2">
                      <div>
                        <div className="flex items-center gap-2 font-medium">
                          <CalendarClock className="h-4 w-4" /> {copy("", String(recipe.name || id))}
                        </div>
                        <p className="mt-2 text-sm text-muted-foreground">{copy(".summary", String(recipe.summary || ""))}</p>
                      </div>
                      <Badge variant="muted">{cadence !== cadenceKey ? cadence : cadenceRaw || t(language, "act.status.draft")}</Badge>
                    </div>
                    <p className="mt-3 text-sm">{copy(".value", String(recipe.user_value || ""))}</p>
                    <div className="mt-3 flex flex-wrap gap-2">
                      <Badge variant="success"><ShieldCheck className="h-3 w-3" /> {t(language, "act.automation.local")}</Badge>
                      {consent.requires_user_enable ? <Badge variant="warning">{t(language, "act.automation.consent")}</Badge> : null}
                      {creates.slice(0, 2).map((item) => {
                        const key = `act.creates.${item}`;
                        const label = t(language, key);
                        return <Badge key={item} variant="muted">{label === key ? item : label}</Badge>;
                      })}
                    </div>
                    {(() => {
                      const installedWorkflow = installedRecipes.get(id);
                      const installedMetadata = (installedWorkflow?.metadata || {}) as Record<string, unknown>;
                      const isEnabled = installedMetadata.automation_state === "enabled";
                      const isInstalling = installRecipe.isPending && installRecipe.variables?.recipeId === id;
                      type InstallResult = { recipe?: { recipe_id?: string }; enabled?: boolean } | undefined;
                      const last = installRecipe.data?.data as InstallResult;
                      const lastRid = last && last.recipe && last.recipe.recipe_id ? String(last.recipe.recipe_id) : "";
                      const justSucceeded = !installRecipe.isPending && lastRid === id;
                      const installed = Boolean(installedWorkflow);
                      const enabled = isEnabled || Boolean(justSucceeded && last?.enabled);
                      const btnLabel = isInstalling
                        ? t(language, installRecipe.variables?.enabled ? "act.automation.enabling" : "act.automation.creating")
                        : enabled
                          ? t(language, "act.automation.active")
                          : installed
                            ? t(language, "act.automation.enable")
                            : justSucceeded
                              ? t(language, "act.automation.created")
                              : t(language, "act.automation.create");
                      return (
                        <>
                          <Button
                            className="mt-4 w-full"
                            variant={enabled || installed ? "secondary" : "outline"}
                            disabled={!id || isInstalling || enabled}
                            onClick={() => {
                              installRecipe.mutate({ recipeId: id, enabled: installed });
                            }}
                          >
                            {btnLabel}
                          </Button>
                          {justSucceeded && !enabled ? (
                            <p className="mt-1 text-[10px] text-green-600">{t(language, "act.automation.draftReady")}</p>
                          ) : null}
                          {installed && !enabled && !justSucceeded ? (
                            <p className="mt-1 text-[10px] text-muted-foreground">{t(language, "act.automation.enableHint")}</p>
                          ) : null}
                          {enabled ? (
                            <p className="mt-1 text-[10px] text-green-600">{t(language, "act.automation.activeHint")}</p>
                          ) : null}
                        </>
                      );
                    })()}
                  </div>
                );
              })}
            </div>
          );
        }}
      </DataPanel>
      <LazyPanel language={language} resetKey="workflow-history">
        <WorkflowRunHistory language={language} workflows={workflows} />
      </LazyPanel>
      {mode === "basic" ? (
        <DataPanel
          title={t(language, "act.trigger.title")}
          description={t(language, "act.trigger.detail")}
          result={triggers.data}
          className="xl:col-span-2"
        >
          {(data) => <TriggerSummary data={data as Record<string, unknown>} />}
        </DataPanel>
      ) : (
        <>
      <Card>
        <CardHeader>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <CardTitle className="flex items-center gap-2"><GitBranch className="h-4 w-4" /> {t(language, "act.workflow.graph")}</CardTitle>
            <div className="flex flex-wrap items-center gap-2">
              {workflows.length > 0 ? (
                <select
                  aria-label={t(language, "act.dag.selectWorkflow")}
                  className="h-8 rounded-md border border-border bg-background px-2 text-xs"
                  value={activeWfId}
                  onChange={(e) => setSelectedWorkflowId(e.target.value)}
                >
                  {workflows.map((w) => {
                    const wid = String(w.id || w.workflow_id);
                    return (
                      <option key={wid} value={wid}>
                        {String(w.name || wid)}
                      </option>
                    );
                  })}
                </select>
              ) : null}
              <Badge variant={runStream.connected ? "success" : "muted"}>
                {t(language, runStream.connected ? "act.dag.streamLive" : "act.dag.streamIdle")}
              </Badge>
              <Button size="sm" variant="outline" onClick={addDagStep}>
                {t(language, "act.dag.addStep")}
              </Button>
              {activeWfId ? (
                <Button size="sm" disabled={saveDag.isPending} onClick={() => saveDag.mutate()}>
                  {t(language, "act.dag.save")}
                </Button>
              ) : null}
            </div>
          </div>
          <CardDescription>{t(language, "act.workflow.graphDetail")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          {saveDag.data ? <OperationResult result={saveDag.data} successLabel={t(language, "act.dag.saved")} /> : null}
          <LazyPanel language={language} resetKey="workflow-graph">
            <WorkflowGraph
              nodes={draftNodes}
              edges={draftEdges}
              onConnect={handleConnect}
              onNodeClick={(node) => setSelectedStepId(node.id)}
            />
          </LazyPanel>
          {selectedNode ? (
            <StepInspectorDrawer
              node={selectedNode}
              allNodeIds={draftNodes.map((n) => n.id)}
              language={language}
              onApply={applyStepPatch}
              onRemove={removeStep}
              onClose={() => setSelectedStepId(null)}
            />
          ) : null}
        </CardContent>
      </Card>
      <DataPanel title={t(language, "act.panel.definitions")} result={defs.data}>
        {() => (
          <div className="space-y-3">
            <div className="grid gap-2 rounded-md border border-border p-3">
              <div className="flex flex-wrap gap-2">
                <Input value={name} onChange={(event) => setName(event.target.value)} placeholder={t(language, "act.workflow.namePlaceholder")} />
                <Button disabled={create.isPending} onClick={() => create.mutate()}>{t(language, "act.workflow.create")}</Button>
              </div>
              <Textarea value={importText} onChange={(event) => setImportText(event.target.value)} placeholder={t(language, "act.workflow.importPlaceholder")} />
              <Button variant="outline" disabled={!importText.trim() || importWorkflow.isPending} onClick={() => importWorkflow.mutate()}>{t(language, "act.workflow.import")}</Button>
              {create.data ? <OperationResult result={create.data} successLabel={t(language, "act.workflow.created")} /> : null}
              {importWorkflow.data ? <OperationResult result={importWorkflow.data} successLabel={t(language, "act.workflow.imported")} /> : null}
            </div>
            {workflows.length ? workflows.map((workflow) => {
              const id = String(workflow.id || workflow.workflow_id);
              return (
                <div key={id} className="rounded-md border border-border p-3">
                  <div className="font-medium">{String(workflow.name || id)}</div>
                  <div className="mt-2 flex gap-2">
                    <ActionButton label={t(language, "act.workflow.run")} action={() => latticeApi.runWorkflow(id)} invalidate={["workflowRuns", "workflowDefinitionRuns", "activityRuns"]} />
                    <ActionButton
                      label={t(language, "act.workflow.export")}
                      successLabel={t(language, "act.workflow.downloaded")}
                      action={async () => {
                        const result = await latticeApi.exportWorkflow(id);
                        if (result.ok) downloadJson(result.data, String(workflow.name || id));
                        return result;
                      }}
                    />
                  </div>
                  <BrainEventTriggerForm workflow={workflow} language={language} />
                </div>
              );
            }) : <EntityList items={[]} />}
          </div>
        )}
      </DataPanel>
      <DataPanel title={t(language, "act.panel.triggers")} result={triggers.data} className="xl:col-span-2">
        {(data) => <StructuredView value={data} />}
      </DataPanel>
        </>
      )}
    </div>
  );
}

function TriggerSummary({ data }: { data: Record<string, unknown> }) {
  const language = useAppStore((state) => state.language);
  const armed = asArray<Record<string, unknown>>(data.armed);
  const running = data.running !== false;
  if (!armed.length) {
    return <EmptyState title={t(language, "act.trigger.empty")} />;
  }
  return (
    <div className="grid gap-2">
      {armed.map((trigger, index) => {
        const kindKey = `act.trigger.when.${String(trigger.kind || "")}`;
        const when = t(language, kindKey);
        const title = firstString(trigger.name, trigger.label)
          || t(language, "act.workflow.fallbackName", { index: index + 1 });
        return (
          <div
            key={String(trigger.workflow_id || trigger.id || index)}
            className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-border p-3 bg-background"
          >
            <div>
              <div className="font-medium">{title}</div>
              <div className="mt-1 text-sm text-muted-foreground">
                {when === kindKey ? t(language, "act.trigger.when.unknown") : when}
              </div>
            </div>
            <Badge variant={running ? "success" : "muted"}>
              {t(language, running ? "act.trigger.running" : "act.trigger.paused")}
            </Badge>
          </div>
        );
      })}
    </div>
  );
}

function manualWorkflowNodes(language: Language): Array<Record<string, unknown>> {
  return [
    {
      id: "trigger",
      type: "trigger",
      name: t(language, "act.workflow.manualStart"),
      config: { trigger: "manual" },
      next: "output",
    },
    {
      id: "output",
      type: "output",
      name: t(language, "act.workflow.output"),
      config: { value: t(language, "act.workflow.completed") },
      next: null,
    },
  ];
}
