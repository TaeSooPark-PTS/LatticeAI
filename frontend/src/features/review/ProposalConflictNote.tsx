import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { FileWarning, RotateCcw } from "lucide-react";

import { t, type Language } from "@/i18n";
import { PendingRejection, canRebase, rebaseProposal, type RebaseOutcome } from "./proposalRebase";

export function ProposalConflictNote({
  language,
  itemId,
  kind,
  onResolved,
}: {
  language: Language;
  itemId: string;
  kind?: string;
  onResolved?: (outcome: RebaseOutcome) => void;
}) {
  const qc = useQueryClient();
  const [outcome, setOutcome] = React.useState<RebaseOutcome | null>(null);
  const pending = React.useRef<PendingRejection | null>(null);
  const rebase = useMutation({
    mutationFn: () => pending.current?.original === itemId ? pending.current.retry() : rebaseProposal(itemId),
    onError: (error) => {
      if (error instanceof PendingRejection) pending.current = error;
    },
    onSuccess: async (result) => {
      pending.current = null;
      setOutcome(result);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["pendingProposals"] }),
        qc.invalidateQueries({ queryKey: ["proposalCounts"] }),
        qc.invalidateQueries({ queryKey: ["automationReviews"] }),
        qc.invalidateQueries({ queryKey: ["reviewItems"] }),
      ]);
      onResolved?.(result);
    },
  });

  return (
    <div className="proposal-conflict-note" role="alert" data-testid="proposal-conflict-note">
      <div className="proposal-conflict-head">
        <FileWarning className="h-4 w-4" aria-hidden="true" />
        <strong>{t(language, "proposals.conflict.title")}</strong>
      </div>
      <p>{t(language, canRebase(kind) ? "proposals.conflict.detail" : "proposals.conflict.askAgain")}</p>
      {!canRebase(kind) ? null : outcome === "rebased" ? (
        <p className="proposal-conflict-done" role="status">{t(language, "proposals.conflict.rebased")}</p>
      ) : outcome === "already_applied" ? (
        <p className="proposal-conflict-done" role="status">{t(language, "proposals.conflict.alreadyApplied")}</p>
      ) : (
        <button
          type="button"
          className="proposal-conflict-rebase"
          disabled={rebase.isPending}
          onClick={() => rebase.mutate()}
        >
          <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
          {rebase.isPending
            ? t(language, "proposals.conflict.rebasing")
            : t(language, rebase.error instanceof PendingRejection ? "proposals.conflict.retryClose" : "proposals.conflict.rebase")}
        </button>
      )}
      {rebase.isError ? (
        <small className="proposal-conflict-error">
          {t(language, rebase.error instanceof PendingRejection ? "proposals.conflict.closeFailed" : "proposals.conflict.failed", {
            reason: rebase.error instanceof Error ? rebase.error.message : String(rebase.error),
          })}
        </small>
      ) : null}
    </div>
  );
}
