import { localDay } from "@/lib/storedTime";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { GitMerge, RotateCcw, RefreshCw } from "lucide-react";
import type { ApiResult } from "@/api/base";
import {
  brainGovernanceApi,
  type EntityMergeCandidate,
  type RejectedEntityPair,
} from "@/api/brainGovernance";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { t, type Language } from "@/i18n";

export function EntityMergePanel({ language }: { language: Language }) {
  const queryClient = useQueryClient();
  const candidatesQuery = useQuery({
    queryKey: ["brain-entity-candidates"],
    queryFn: () => brainGovernanceApi.entityCandidates(),
  });

  const action = useMutation({
    mutationFn: (run: () => Promise<ApiResult<unknown>>) => run(),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["brain-entity-candidates"] });
      void queryClient.invalidateQueries({ queryKey: ["graph"] });
    },
  });
  const problem = action.data && !action.data.ok
    ? action.data.error || t(language, "brain.gov.entities.failed")
    : "";

  const merge = (cand: EntityMergeCandidate) =>
    action.mutate(() =>
      brainGovernanceApi.entityMerge({
        canonical_id: cand.canonical_id,
        duplicate_id: cand.duplicate_id,
        rationale: cand.rationale,
        signals: cand.signals as unknown as Record<string, unknown>,
      }),
    );
  const reject = ({ canonical_id, duplicate_id }: EntityMergeCandidate) =>
    action.mutate(() => brainGovernanceApi.entityReject({ canonical_id, duplicate_id }));
  const withdraw = ({ node_a, node_b }: RejectedEntityPair) =>
    action.mutate(() =>
      brainGovernanceApi.entityWithdrawRejection({ canonical_id: node_a, duplicate_id: node_b }),
    );
  const rollback = (merge_id: string) =>
    action.mutate(() => brainGovernanceApi.entityRollback({ merge_id, add_do_not_merge: true }));

  const candidates = candidatesQuery.data?.data?.candidates ?? [];
  const recentMerges = candidatesQuery.data?.data?.recent_merges ?? [];
  const rejected = candidatesQuery.data?.data?.rejected ?? [];

  return (
    <Card data-testid="entity-merge-panel">
      <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2">
        <CardTitle className="flex items-center gap-2 text-base">
          <GitMerge className="h-4 w-4" aria-hidden="true" />
          {t(language, "brain.gov.entities.title")}
        </CardTitle>
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => void candidatesQuery.refetch()}
        >
          <RefreshCw className="mr-1 h-3.5 w-3.5" aria-hidden="true" />
          {t(language, "brain.gov.refresh")}
        </Button>
      </CardHeader>
      <CardContent className="space-y-4">
        {problem ? <p role="alert" className="text-sm text-destructive">{problem}</p> : null}
        <section className="space-y-2">
          <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t(language, "brain.gov.entities.candidates")} ({candidates.length})
          </h4>
          {candidates.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              {t(language, "brain.gov.entities.noCandidates")}
            </p>
          ) : (
            <ul className="space-y-2">
              {candidates.map((cand) => (
                <li
                  key={`${cand.canonical_id}-${cand.duplicate_id}`}
                  className="rounded-md border p-3 text-sm space-y-1.5"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span className="font-medium">
                      {cand.canonical_title} ← {cand.duplicate_title}
                    </span>
                    <div className="flex items-center gap-1.5">
                      <Badge variant="muted">{cand.node_type}</Badge>
                      <Badge variant="default">
                        {t(language, "brain.gov.entities.score")}:{" "}
                        {Math.round(cand.signals.combined_score * 100)}%
                      </Badge>
                    </div>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {t(language, cand.signals.exact_key_match ? "brain.gov.entities.sameName" : "brain.gov.entities.closeName")}
                    {cand.signals.homonym_risk ? ` ${t(language, "brain.gov.entities.homonym")}` : ""}
                  </p>
                  <div className="flex gap-2">
                    <Button
                      type="button"
                      size="sm"
                      data-testid={`merge-candidate-${cand.duplicate_id}`}
                      disabled={action.isPending}
                      onClick={() => merge(cand)}
                    >
                      {t(language, "brain.gov.entities.merge")}
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid={`reject-candidate-${cand.duplicate_id}`}
                      disabled={action.isPending}
                      onClick={() => reject(cand)}
                    >
                      {t(language, "brain.gov.entities.reject")}
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="space-y-2">
          <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
            {t(language, "brain.gov.entities.recentMerges")} ({recentMerges.length})
          </h4>
          {recentMerges.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              {t(language, "brain.gov.entities.noMerges")}
            </p>
          ) : (
            <ul className="space-y-2">
              {recentMerges.map((rec) => (
                <li
                  key={rec.merge_id}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-3 text-sm"
                >
                  <div>
                    <div className="font-medium">
                      {rec.canonical_title ?? rec.canonical_id} ← {rec.duplicate_title ?? rec.duplicate_id}
                    </div>
                    <div className="text-xs text-muted-foreground">{rec.actor} · {localDay(rec.created_at)}</div>
                  </div>
                  {rec.rolled_back_at ? (
                    <Badge variant="muted">
                      {t(language, "brain.gov.entities.rolledBack")}
                    </Badge>
                  ) : (
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid={`rollback-merge-${rec.merge_id}`}
                      disabled={action.isPending}
                      onClick={() => rollback(rec.merge_id)}
                    >
                      <RotateCcw className="mr-1 h-3.5 w-3.5" aria-hidden="true" />
                      {t(language, "brain.gov.entities.rollback")}
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          )}
          <p className="text-xs text-muted-foreground">{t(language, "brain.gov.entities.rollbackHint")}</p>
        </section>

        {rejected.length > 0 ? (
          <section className="space-y-2">
            <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              {t(language, "brain.gov.entities.rejected")} ({rejected.length})
            </h4>
            <ul className="space-y-2">
              {rejected.map((pair) => (
                <li
                  key={`${pair.node_a}-${pair.node_b}`}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md border p-3 text-sm"
                >
                  <span className="font-medium">{pair.title_a} ≠ {pair.title_b}</span>
                  <Button type="button" size="sm" variant="ghost" disabled={action.isPending} onClick={() => withdraw(pair)}>
                    {t(language, "brain.gov.entities.withdraw")}
                  </Button>
                </li>
              ))}
            </ul>
          </section>
        ) : null}
      </CardContent>
    </Card>
  );
}
