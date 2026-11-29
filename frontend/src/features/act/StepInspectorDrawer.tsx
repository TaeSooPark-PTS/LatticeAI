import * as React from "react";
import type { Node } from "reactflow";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { t, type Language } from "@/i18n";
import type { DagNodeData } from "./dagLayout";

const NODE_TYPES = ["trigger", "tool", "skill", "plugin", "agent", "condition", "output"] as const;

export function StepInspectorDrawer({
  node,
  allNodeIds,
  language,
  onApply,
  onRemove,
  onClose,
}: {
  node: Node<DagNodeData>;
  allNodeIds: string[];
  language: Language;
  onApply: (id: string, patch: Partial<DagNodeData>) => void;
  onRemove: (id: string) => void;
  onClose: () => void;
}) {
  const [label, setLabel] = React.useState(node.data.label);
  const [nodeType, setNodeType] = React.useState(node.data.nodeType);
  const [nextId, setNextId] = React.useState(node.data.next ?? "");
  const [configText, setConfigText] = React.useState(() => JSON.stringify(node.data.config, null, 2));
  const [jsonError, setJsonError] = React.useState(false);

  React.useEffect(() => {
    setLabel(node.data.label);
    setNodeType(node.data.nodeType);
    setNextId(node.data.next ?? "");
    setConfigText(JSON.stringify(node.data.config, null, 2));
    setJsonError(false);
  }, [node]);

  const handleApply = () => {
    try {
      const parsed = JSON.parse(configText) as unknown;
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        setJsonError(true);
        return;
      }
      setJsonError(false);
      onApply(node.id, {
        label: label.trim() || node.id,
        nodeType,
        next: nextId || null,
        config: parsed as Record<string, unknown>,
      });
    } catch {
      setJsonError(true);
    }
  };

  return (
    <aside
      data-testid="step-inspector-drawer"
      className="space-y-3 rounded-lg border border-border bg-card p-3"
    >
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <strong className="text-sm">{t(language, "act.dag.inspectorTitle")}</strong>
          <Badge variant="muted">{node.id}</Badge>
          <Badge variant={node.data.status === "failed" ? "warning" : "default"}>
            {node.data.status}
          </Badge>
        </div>
        <Button size="sm" variant="ghost" onClick={onClose}>
          {t(language, "act.dag.close")}
        </Button>
      </div>

      <div className="grid gap-2 sm:grid-cols-3">
        <label className="space-y-1 text-xs">
          <span>{t(language, "act.dag.stepName")}</span>
          <Input
            aria-label={t(language, "act.dag.stepName")}
            value={label}
            onChange={(e) => setLabel(e.target.value)}
          />
        </label>

        <label className="space-y-1 text-xs">
          <span>{t(language, "act.dag.stepType")}</span>
          <select
            aria-label={t(language, "act.dag.stepType")}
            className="h-9 w-full rounded-md border border-border bg-background px-2 text-sm"
            value={nodeType}
            onChange={(e) => setNodeType(e.target.value)}
          >
            {NODE_TYPES.map((kind) => (
              <option key={kind} value={kind}>
                {kind}
              </option>
            ))}
          </select>
        </label>

        <label className="space-y-1 text-xs">
          <span>{t(language, "act.dag.nextStep")}</span>
          <select
            aria-label={t(language, "act.dag.nextStep")}
            className="h-9 w-full rounded-md border border-border bg-background px-2 text-sm"
            value={nextId}
            onChange={(e) => setNextId(e.target.value)}
          >
            <option value="">{t(language, "act.dag.nextNone")}</option>
            {allNodeIds
              .filter((id) => id !== node.id)
              .map((id) => (
                <option key={id} value={id}>
                  {id}
                </option>
              ))}
          </select>
        </label>
      </div>

      <label className="block space-y-1 text-xs">
        <span>{t(language, "act.dag.configJson")}</span>
        <Textarea
          aria-label={t(language, "act.dag.configJson")}
          rows={3}
          value={configText}
          onChange={(e) => setConfigText(e.target.value)}
        />
      </label>

      {jsonError ? (
        <p role="alert" className="text-xs text-destructive">
          {t(language, "act.dag.invalidJson")}
        </p>
      ) : null}

      <div className="flex flex-wrap gap-2">
        <Button size="sm" onClick={handleApply}>
          {t(language, "act.dag.applyStep")}
        </Button>
        <Button size="sm" variant="destructive" onClick={() => onRemove(node.id)}>
          {t(language, "act.dag.removeStep")}
        </Button>
      </div>
    </aside>
  );
}
