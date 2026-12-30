import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Globe, ShieldAlert } from "lucide-react";

import {
  latticeApi,
  normalizeCloudStatus,
  type CloudContextPreview,
  type CloudProviderStatus,
  type CloudTokenBudget,
  type NetworkBoundaryOption,
  type NetworkBoundaryState,
} from "@/api/client";
import { CloudProviderConfigForm } from "@/components/CloudProviderConfigForm";
import { EmptyState } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t, type Language } from "@/i18n";
import { useConversationSession } from "@/features/brain/conversationSession";
import { useAppStore } from "@/store/appStore";

const RISK_VARIANT: Record<string, "success" | "warning" | "danger"> = {
  low: "success",
  medium: "warning",
  high: "danger",
};

function optionLabel(option: NetworkBoundaryOption, language: Language): string {
  return language === "ko" ? option.label_ko || option.label : option.label;
}

function optionSummary(option: NetworkBoundaryOption, language: Language): string {
  return language === "ko" ? option.summary_ko || option.summary : option.summary;
}

function optionWarning(option: NetworkBoundaryOption, language: Language): string {
  const warning = language === "ko" ? option.warning_ko || option.warning : option.warning;
  return warning || "";
}

export function NetworkBoundaryPanel() {
  const qc = useQueryClient();
  const language = useAppStore((state) => state.language);
  const workspaceId = useAppStore((state) => state.workspaceId);
  const origin = useAppStore((store) => store.apiBase) || window.location.origin;
  const [selected, setSelected] = React.useState<string | null>(null);
  const [acknowledged, setAcknowledged] = React.useState(false);
  const [applyScope, setApplyScope] = React.useState<"default" | "session">("default");
  const [sessionApplied, setSessionApplied] = React.useState(false);
  const [probe, setProbe] = React.useState("");
  const setPreferLocalOnly = useConversationSession((store) => store.setPreferLocalOnly);
  const setWebFallbackSession = useConversationSession((store) => store.setWebFallbackSession);

  const state = useQuery({ queryKey: ["networkBoundary", workspaceId], queryFn: latticeApi.networkBoundary });
  const cloud = useQuery({ queryKey: ["cloudStatus"], queryFn: latticeApi.cloudStatus });
  const apply = useMutation({
    mutationFn: (input: { mode: string; ack: boolean }) =>
      latticeApi.setNetworkBoundary(input.mode, input.ack),
    onSuccess: (result) => {
      if (!result.ok) return;
      qc.invalidateQueries({ queryKey: ["networkBoundary"] });
      setSelected(null);
      setAcknowledged(false);
    },
  });
  const savePolicy = useMutation({
    mutationFn: (patch: { auto_commit?: boolean; allow_multimodal?: boolean }) =>
      latticeApi.setHybridPolicy(patch),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["networkBoundary"] }),
  });
  const preview = useMutation({
    mutationFn: (message: string) => latticeApi.previewCloudContext(message),
  });
  const [excluded, setExcluded] = React.useState<string[]>([]);
  const markNode = useMutation({
    mutationFn: (input: { nodeId: string; localOnly: boolean }) =>
      latticeApi.setNodeSensitivity(input.nodeId, input.localOnly),
    onSuccess: (result, input) => {
      if (!result.ok) return;
      setExcluded((prev) =>
        input.localOnly
          ? [...prev, input.nodeId]
          : prev.filter((id) => id !== input.nodeId),
      );
    },
  });

  const data: NetworkBoundaryState | undefined = state.data?.ok ? state.data.data : undefined;
  const catalog = data?.catalog ?? [];
  const active = data?.mode ?? "";
  const draft = selected ?? active;
  const draftOption = catalog.find((option) => option.id === draft);
  const ackOption = draftOption?.requires_ack && draft !== active ? draftOption : undefined;
  const needsAck = ackOption !== undefined;
  const blocked = needsAck && !acknowledged;
  const unchanged = draft === active;
  const policy = data?.policy ?? {};
  const previewData: CloudContextPreview | undefined = preview.data?.ok
    ? preview.data.data
    : undefined;

  const connection = (
    <div className="flex flex-wrap items-center gap-2 text-xs">
      <label className="min-w-0">
        {t(language, "system.network.serverAddress")}
        <input className="ml-1 max-w-full rounded border bg-background px-2 py-1" readOnly value={origin} onFocus={(event) => event.currentTarget.select()} />
      </label>
      <Button size="sm" variant="outline" onClick={() => void state.refetch()}>{t(language, "system.network.retry")}</Button>
    </div>
  );

  if (state.isLoading) {
    return (
      <Card>
        <CardHeader>
          <CardTitle>{t(language, "system.network.title")}</CardTitle>
        </CardHeader>
        <CardContent>
          <p className="text-sm text-muted-foreground">{t(language, "ui.loading")}</p>
        </CardContent>
      </Card>
    );
  }

  if (!data || catalog.length === 0) {
    return (
      <Card>
        <CardHeader>
          <CardTitle>{t(language, "system.network.title")}</CardTitle>
        </CardHeader>
        <CardContent>
          {connection}
          <EmptyState title={t(language, "ui.requestUnavailable")} detail={state.data?.error} />
        </CardContent>
      </Card>
    );
  }

  return (
    <Card
      className="settings-dial"
      id="network-boundary-panel"
      data-testid="network-boundary-panel"
      onFocusCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) void state.refetch();
      }}
    >
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Globe className="h-4 w-4" aria-hidden="true" />
          {t(language, "system.network.title")}
        </CardTitle>
        <CardDescription>{t(language, "system.network.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {connection}
        <p className="text-sm text-muted-foreground">
          {t(language, "system.network.current")}:{" "}
          <strong data-testid="network-boundary-active">
            {language === "ko" ? data.label_ko || data.label : data.label}
          </strong>
        </p>

        <CloudBudgetMeter language={language} budget={data.token_budget} />

        <div
          className="space-y-2"
          role="radiogroup"
          aria-label={t(language, "system.network.title")}
        >
          {catalog.map((option) => {
            const isDraft = option.id === draft;
            return (
              <button
                key={option.id}
                type="button"
                role="radio"
                aria-checked={isDraft}
                data-testid={`network-boundary-option-${option.id}`}
                onClick={() => {
                  setSelected(option.id);
                  setAcknowledged(false);
                  setSessionApplied(false);
                  apply.reset();
                }}
                className={`settings-dial-option ${isDraft ? "is-active" : ""}`}
              >
                <span className="flex items-center gap-2">
                  <strong className="text-sm">{optionLabel(option, language)}</strong>
                  <Badge variant={RISK_VARIANT[option.risk] || "warning"}>
                    {t(language, `system.permission.risk.${option.risk}`)}
                  </Badge>
                  {option.id === active ? (
                    <Badge variant="muted">{t(language, "system.network.current")}</Badge>
                  ) : null}
                </span>
                <p className="mt-1 block text-xs text-muted-foreground">
                  {optionSummary(option, language)}
                </p>
              </button>
            );
          })}
        </div>

        {ackOption ? (
          <div className="space-y-2 rounded-md border border-border bg-muted p-3">
            <p className="flex items-start gap-2 text-xs">
              <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" aria-hidden="true" />
              <span>{optionWarning(ackOption, language)}</span>
            </p>
            <label className="flex items-center gap-2 text-xs">
              <input
                type="checkbox"
                data-testid="network-boundary-ack"
                checked={acknowledged}
                onChange={(event) => setAcknowledged(event.target.checked)}
              />
              {t(language, "system.network.ack")}
            </label>
          </div>
        ) : null}

        <div
          className="flex flex-wrap gap-2"
          role="radiogroup"
          aria-label={t(language, "system.network.scope.aria")}
        >
          <label className="flex items-center gap-1.5 text-xs">
            <input
              type="radio"
              name="network-boundary-scope"
              data-testid="network-boundary-scope-session"
              checked={applyScope === "session"}
              onChange={() => {
                setApplyScope("session");
                setSessionApplied(false);
              }}
            />
            {t(language, "system.network.scope.session")}
          </label>
          <label className="flex items-center gap-1.5 text-xs">
            <input
              type="radio"
              name="network-boundary-scope"
              data-testid="network-boundary-scope-default"
              checked={applyScope === "default"}
              onChange={() => {
                setApplyScope("default");
                setSessionApplied(false);
              }}
            />
            {t(language, "system.network.scope.default")}
          </label>
        </div>

        <Button
          data-testid="network-boundary-apply"
          disabled={(applyScope === "default" && unchanged) || blocked || apply.isPending}
          onClick={() => {
            if (applyScope === "session") {
              setPreferLocalOnly(draft === "local_only");
              setWebFallbackSession(draft !== "local_only");
              setSessionApplied(true);
              return;
            }
            apply.mutate({ mode: draft, ack: acknowledged });
          }}
        >
          {t(language, "system.network.apply")}
        </Button>

        <div role="alert" className={apply.data && !apply.data.ok ? "" : "sr-only"}>
          {apply.data && !apply.data.ok ? (
            <EmptyState title={t(language, "ui.requestUnavailable")} detail={apply.data.error} />
          ) : null}
        </div>
        <div role="status" className={apply.data?.ok || sessionApplied ? "" : "sr-only"}>
          {sessionApplied ? (
            <Badge variant="success" data-testid="network-boundary-session-applied">
              {t(language, "system.network.scope.sessionApplied")}
            </Badge>
          ) : apply.data?.ok ? (
            <Badge variant="success" data-testid="network-boundary-applied">
              {t(language, "ui.requestCompleted")}
            </Badge>
          ) : null}
        </div>

        <div className="space-y-2 rounded-md border border-border p-3">
          <p className="text-xs font-medium">{t(language, "system.network.preview.title")}</p>
          <p className="text-xs text-muted-foreground">
            {t(language, "system.network.preview.hint")}
          </p>
          <div className="flex flex-wrap gap-2">
            <input
              type="text"
              data-testid="network-boundary-probe"
              value={probe}
              onChange={(event) => setProbe(event.target.value)}
              placeholder={t(language, "system.network.preview.placeholder")}
              className="min-w-0 flex-1 rounded-md border border-border bg-background px-2 py-1 text-xs"
            />
            <Button
              variant="outline"
              data-testid="network-boundary-preview"
              disabled={!probe.trim() || preview.isPending}
              onClick={() => preview.mutate(probe.trim())}
            >
              {t(language, "system.network.preview.run")}
            </Button>
          </div>

          {previewData ? (
            <div className="space-y-1" data-testid="network-boundary-preview-result">
              {!previewData.allows_cloud ? (
                <p className="text-xs text-muted-foreground">
                  {t(language, "system.network.preview.localOnly")}
                </p>
              ) : null}
              {previewData.would_block ? (
                <Badge variant="danger">
                  {t(language, "system.network.preview.blocked")}
                </Badge>
              ) : null}
              {previewData.titles.length === 0 ? (
                <p className="text-xs text-muted-foreground">
                  {t(language, "system.network.preview.empty")}
                </p>
              ) : (
                <>
                  <p className="text-xs text-muted-foreground">
                    {t(language, "system.network.preview.count", {
                      count: previewData.titles.length,
                    })}
                    {" · "}
                    {t(language, "system.network.preview.tokens", {
                      tokens: previewData.token_estimate,
                    })}
                  </p>
                  <ul className="space-y-0.5">
                    {previewData.titles.map((title, index) => {
                      const nodeId = previewData.node_ids[index];
                      const held = nodeId ? excluded.includes(nodeId) : false;
                      return (
                        <li
                          key={`${nodeId || title}-${index}`}
                          className="flex items-start justify-between gap-2 text-xs"
                        >
                          <span className={held ? "line-through opacity-60" : undefined}>
                            · {title}
                          </span>
                          {nodeId ? (
                            <button
                              type="button"
                              data-testid={`network-boundary-hold-${index}`}
                              className="shrink-0 underline underline-offset-2 opacity-80 hover:opacity-100"
                              disabled={markNode.isPending}
                              onClick={() =>
                                markNode.mutate({ nodeId, localOnly: !held })
                              }
                            >
                              {t(
                                language,
                                held
                                  ? "system.network.preview.release"
                                  : "system.network.preview.hold",
                              )}
                            </button>
                          ) : null}
                        </li>
                      );
                    })}
                  </ul>
                </>
              )}
            </div>
          ) : null}
          {preview.data && !preview.data.ok ? (
            <EmptyState title={t(language, "ui.requestUnavailable")} detail={preview.data.error} />
          ) : null}
        </div>

        {data.allows_cloud ? (
          <div className="space-y-2 rounded-md border border-border p-3" data-testid="network-boundary-policy">
            <CloudProviderStatusRow
              language={language}
              loading={cloud.isLoading}
              status={normalizeCloudStatus(cloud.data?.data, Boolean(cloud.data?.ok))}
            />
            <CloudProviderConfigForm
              language={language}
              status={normalizeCloudStatus(cloud.data?.data, Boolean(cloud.data?.ok))}
            />
            <p className="text-xs font-medium">{t(language, "system.network.policy.title")}</p>
            <label className="flex items-start gap-2 text-xs">
              <input
                type="checkbox"
                data-testid="network-boundary-auto-commit"
                checked={Boolean(policy.auto_commit)}
                disabled={savePolicy.isPending}
                onChange={(event) => savePolicy.mutate({ auto_commit: event.target.checked })}
              />
              <span>
                {t(language, "system.network.policy.autoCommit")}
                <span className="mt-0.5 block text-muted-foreground">
                  {t(language, "system.network.policy.autoCommitHint")}
                </span>
              </span>
            </label>
            <label className="flex items-start gap-2 text-xs">
              <input
                type="checkbox"
                data-testid="network-boundary-multimodal"
                checked={Boolean(policy.allow_multimodal)}
                disabled={savePolicy.isPending}
                onChange={(event) => savePolicy.mutate({ allow_multimodal: event.target.checked })}
              />
              <span>
                {t(language, "system.network.policy.multimodal")}
                <span className="mt-0.5 block text-muted-foreground">
                  {t(language, "system.network.policy.multimodalHint")}
                </span>
              </span>
            </label>
          </div>
        ) : null}

        <div className="rounded-md border border-border p-3">
          <p className="text-xs font-medium">{t(language, "system.network.guards")}</p>
          <p className="mt-1 text-xs text-muted-foreground">
            {t(language, "system.network.guards.detail")}
          </p>
          <p className="mt-1 text-xs text-muted-foreground">
            {t(language, "system.network.preview.autoHeld")}
          </p>
        </div>
      </CardContent>
    </Card>
  );
}

function CloudBudgetMeter({ language, budget }: { language: Language; budget?: CloudTokenBudget }) {
  const limit = budget?.max_tokens_per_session;
  const used = budget?.session_used;
  const title = t(language, "system.network.budget.title");
  if (limit == null || used == null) {
    return <p role="status" className="text-xs text-muted-foreground">{t(language, "system.network.budget.unavailable")}</p>;
  }
  const usage = t(language, "system.network.budget.usage", {
    used: used.toLocaleString(language),
    limit: limit.toLocaleString(language),
  });
  const label = limit === 0
    ? t(language, "system.network.budget.zero")
    : used >= limit
      ? t(language, "system.network.budget.exhausted", { usage })
      : usage;

  return (
    <div className="space-y-1 text-xs tabular-nums">
      <p className="font-medium">{title}</p>
      <div
        className="h-1.5 overflow-hidden rounded-full bg-muted"
        role="meter"
        aria-label={title}
        aria-valuemin={0}
        aria-valuemax={Math.max(limit, 1)}
        aria-valuenow={Math.min(used, limit)}
        aria-valuetext={label}
      >
        <div className="h-full bg-primary" style={{ width: `${limit === 0 ? 0 : Math.min(used / limit, 1) * 100}%` }} />
      </div>
      <p className="text-muted-foreground">{label}</p>
    </div>
  );
}

function cloudStatusIdentity(language: Language, status: CloudProviderStatus): string {
  if (status.mode === "cli_oauth" && status.provider && status.model) {
    return t(language, "system.network.cloudStatus.identity.cli", {
      provider: status.provider,
      model: status.model,
    });
  }
  if (status.provider && status.model) {
    return t(language, "system.network.cloudStatus.identity", {
      provider: status.provider,
      model: status.model,
    });
  }
  if (status.model) {
    return t(language, "system.network.cloudStatus.identity.model", { model: status.model });
  }
  return status.provider;
}

function CloudProviderStatusRow({
  language,
  loading,
  status,
}: {
  language: Language;
  loading: boolean;
  status: CloudProviderStatus;
}) {
  const modeKey = status.mode === "cli_oauth"
    ? "system.network.cloudStatus.cli"
    : status.mode === "api_key"
      ? "system.network.cloudStatus.apiKey"
      : "system.network.cloudStatus.none";
  const identity = status.configured ? cloudStatusIdentity(language, status) : "";

  return (
    <div className="space-y-1" data-testid="network-cloud-status">
      <p className="text-xs font-medium">{t(language, "system.network.cloudStatus.title")}</p>
      {loading ? (
        <p className="text-xs text-muted-foreground" data-testid="network-cloud-status-loading">
          {t(language, "system.network.cloudStatus.loading")}
        </p>
      ) : status.configured ? (
        <p className="text-xs" data-testid="network-cloud-status-ready">
          {t(language, modeKey)}
          {identity ? ` · ${identity}` : ""}
        </p>
      ) : (
        <p className="text-xs text-muted-foreground" data-testid="network-cloud-status-none">
          {t(language, "system.network.cloudStatus.none")}
          <span className="mt-0.5 block">{t(language, "system.network.cloudStatus.none.hint")}</span>
        </p>
      )}
    </div>
  );
}
