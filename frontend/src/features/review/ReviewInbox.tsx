import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type ApiResult, latticeApi, type ReviewItem, type ReviewSourceFilter, type ReviewStatusFilter } from "@/api/client";
import { EmptyState, LoadingPanel, Tabs } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { useWaitingForVoice } from "@/features/voice/session";
import { BulkReviewBar, isBulkEligible } from "./BulkReviewBar";
import { ReviewCard } from "./ReviewCard";
import {
  defaultSnoozeUntil,
  reviewSourceFilters,
  reviewStatusFilters,
  type ReviewAction,
  type ReviewFeedback,
} from "./reviewHelpers";

const NEEDS_PRESS = "needs_press";
type Act = (item: ReviewItem, action: ReviewAction, hadRunBefore?: boolean, reason?: string, byVoice?: boolean) => Promise<ApiResult<ReviewItem>>;

function SpokenReview({ item, onAction }: { item: ReviewItem; onAction: Act }) {
  useWaitingForVoice(item.id, item.title, item.effective_status === "pending", async (approve) => {
    const result = await onAction(item, approve ? "approve" : "dismiss", false, undefined, true);
    if (result.ok) return "done";
    return result.error === NEEDS_PRESS ? "press" : "failed";
  });
  return null;
}

export function ReviewInbox() {
  const language = useAppStore((state) => state.language);
  const qc = useQueryClient();
  const [statusFilter, setStatusFilter] = React.useState<ReviewStatusFilter>("pending");
  const [sourceFilter, setSourceFilter] = React.useState<ReviewSourceFilter>("all");
  const [runFeedback, setRunFeedback] = React.useState<Record<string, ReviewFeedback>>({});
  const reviews = useQuery({
    queryKey: ["automationReviews", statusFilter, sourceFilter],
    queryFn: () => latticeApi.automationReviews({
      ...(statusFilter !== "all" ? { status: statusFilter } : {}),
      ...(sourceFilter !== "all" ? { source: sourceFilter } : {}),
    }),
  });
  const items = reviews.data?.data.items || [];
  const [picked, setPicked] = React.useState<string[]>([]);
  const selected = picked.filter((id) => items.some((item) => item.id === id && isBulkEligible(item)));
  const refresh = () => Promise.all([
    qc.invalidateQueries({ queryKey: ["automationReviews"] }),
    qc.invalidateQueries({ queryKey: ["proposalCounts"] }),
    qc.invalidateQueries({ queryKey: ["pendingProposals"] }),
  ]);
  const proposalCounts = useQuery({
    queryKey: ["proposalCounts"],
    queryFn: latticeApi.proposalCounts,
  });
  const pendingProposals = Number(proposalCounts.data?.data?.pending || 0);

  const actOnReview = async (
    item: ReviewItem,
    action: ReviewAction,
    hadRunBefore = false,
    reason?: string,
    byVoice = false,
  ) => {
    const rejectProposal = () =>
      latticeApi.rejectProposal(item.id, reason || "") as unknown as Promise<ApiResult<ReviewItem>>;
    const call =
      action === "approve" ? () => (byVoice ? latticeApi.approveReviewItem(item.id, true) : latticeApi.approveReviewItem(item.id)) :
      action === "dismiss" ? (item.source === "change_proposal" ? rejectProposal : () => latticeApi.dismissReviewItem(item.id)) :
      action === "snooze" ? () => latticeApi.snoozeReviewItem(item.id, defaultSnoozeUntil()) :
      action === "unsnooze" ? () => latticeApi.unsnoozeReviewItem(item.id) :
      () => latticeApi.runNowReviewItem(item.id);
    const result = await call();
    if (!result.ok) {
      if (byVoice && result.error === NEEDS_PRESS) return result;
      const isConflict =
        action === "approve" && item.source === "change_proposal" && result.status === 409;
      setRunFeedback((prev) => ({
        ...prev,
        [item.id]: isConflict
          ? { tone: "error", message: t(language, "proposals.conflict.title"), conflict: true }
          : {
              tone: "error",
              message: t(language, "review.feedback.error"),
              ...(result.error ? { detail: result.error } : {}),
            },
      }));
      return result;
    }
    if (action === "run_now") {
      const payload = result.data.payload || {};
      const provenance = result.data.provenance || {};
      const runId = String(payload.last_run_id || provenance.run_id || "");
      const executedLabel = hadRunBefore ? t(language, "review.regenerated") : t(language, "review.executed");
      setRunFeedback((prev) => ({
        ...prev,
        [item.id]: {
          tone: "success",
          message: runId ? `${executedLabel} · ${runId}` : executedLabel,
        },
      }));
    } else {
      setRunFeedback((prev) => {
        const next = { ...prev };
        delete next[item.id];
        return next;
      });
    }
    await refresh();
    return result;
  };

  if (reviews.isLoading) return <LoadingPanel title={t(language, "review.inbox.title")} />;

  return (
    <div className="review-inbox">
      <div className="review-inbox-head">
        <div>
          <h2 className="text-xl font-bold">{t(language, "review.inbox.title")}</h2>
          <p className="text-sm text-muted-foreground">{t(language, "review.inbox.description")}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {pendingProposals > 0 ? (
            <Badge variant="warning" data-testid="proposal-count-badge">
              {t(language, "review.proposal.badge", { count: pendingProposals })}
            </Badge>
          ) : null}
          {reviews.data ? (
            <Badge variant={reviews.data.ok ? "success" : "warning"}>{reviews.data.ok ? t(language, "review.status.connected") : t(language, "review.status.unavailable")}</Badge>
          ) : null}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-x-6 gap-y-2 py-1">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span id="review-status-filter-label" className="text-xs font-semibold tracking-wide text-muted-foreground">
            {t(language, "review.status.title")}
          </span>
          <Tabs
            tabs={reviewStatusFilters.map((filter) => ({ id: filter.id, label: t(language, filter.labelKey) }))}
            value={statusFilter}
            onChange={(id) => setStatusFilter(id as ReviewStatusFilter)}
            ariaLabelledBy="review-status-filter-label"
          />
        </div>
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span id="review-source-filter-label" className="text-xs font-semibold tracking-wide text-muted-foreground">
            {t(language, "review.source.title")}
          </span>
          <Tabs
            tabs={reviewSourceFilters.map((filter) => ({ id: filter.id, label: t(language, filter.labelKey) }))}
            value={sourceFilter}
            onChange={(id) => setSourceFilter(id as ReviewSourceFilter)}
            ariaLabelledBy="review-source-filter-label"
          />
        </div>
      </div>
      <div className="space-y-2 pt-2">
        <BulkReviewBar
          language={language}
          items={reviews.data?.ok ? items : []}
          selected={selected}
          onSelectedChange={setPicked}
          onDone={refresh}
        />
        {reviews.isError || (reviews.data && !reviews.data.ok) ? (
          <EmptyState
            title={t(language, "review.inbox.loadError")}
            detail={
              <>
                {t(language, "review.inbox.unavailable")}
                {reviews.data?.error ? (
                  <span className="mt-1 block text-xs opacity-75">{reviews.data.error}</span>
                ) : null}
              </>
            }
          />
        ) : !items.length ? (
          <EmptyState
            title={t(language, "review.inbox.empty")}
            detail={statusFilter === "snoozed" ? t(language, "review.inbox.emptySnoozed") : t(language, "review.inbox.emptyPending")}
          />
        ) : (
          <div className="flex flex-col gap-3">
            {items.map((item) => (
              <div key={item.id} className="flex items-start gap-3">
                {isBulkEligible(item) ? (
                  <input
                    type="checkbox"
                    className="mt-5"
                    aria-label={t(language, "review.bulk.selectItem", { title: item.title })}
                    checked={selected.includes(item.id)}
                    onChange={(event) =>
                      setPicked(event.target.checked ? [...selected, item.id] : selected.filter((id) => id !== item.id))
                    }
                  />
                ) : null}
                <SpokenReview item={item} onAction={actOnReview} />
                <div className="min-w-0 flex-1">
                  <ReviewCard item={item} feedback={runFeedback[item.id]} onAction={actOnReview} />
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
