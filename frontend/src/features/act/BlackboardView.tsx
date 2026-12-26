import { Badge } from "@/components/ui/badge";
import { t, type Language } from "@/i18n";

type MultiAgentRoleMode = "live" | "mock" | "unavailable" | "error";

type MultiAgentRoleView = {
  role: string;
  status: string;
  summary?: string;
  mode?: MultiAgentRoleMode | null;
};

type MultiAgentArtifact = {
  artifact_id: string;
  author_role: string;
  kind: string;
  content: { summary: string };
};

type MultiAgentConflict = {
  conflict_id: string;
  claim_a: string;
  claim_b: string;
  resolution: string;
  rationale?: string | null;
};

export type MultiAgentRunView = {
  run_id: string;
  goal: string;
  status: string;
  roles: MultiAgentRoleView[];
  blackboard: MultiAgentArtifact[];
  conflicts: MultiAgentConflict[];
  handoffs?: { from: string; to: string; sha256: string }[];
  final_answer?: string | null;
  review_reason?: string | null;
  verification?: { verdict: string; reasons: string[]; evidence: string[] } | null;
};

export function BlackboardView({
  run,
  language,
}: {
  run: MultiAgentRunView;
  language: Language;
}) {
  return (
    <div data-testid="multi-agent-blackboard" className="space-y-3 rounded-lg border border-border bg-card p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <div className="text-sm font-medium">{run.goal}</div>
          <div className="text-xs text-muted-foreground">{run.run_id}</div>
        </div>
        <Badge variant={run.status === "completed" ? "success" : "muted"}>{run.status}</Badge>
      </div>

      {run.verification?.verdict === "verified" && run.verification.evidence.some((id) => id.startsWith("source:")) ? (
        <Badge variant="success">{t(language, "act.multiAgent.supported")}</Badge>
      ) : null}
      {run.review_reason ? (
        <div className="text-xs text-muted-foreground" data-testid="multi-agent-review-reason">
          {run.review_reason}
        </div>
      ) : null}

      <div className="flex flex-wrap gap-2">
        {run.roles.map((r) => (
          <Badge
            key={r.role}
            variant={r.status === "completed" ? "success" : r.status === "failed" ? "warning" : "muted"}
          >
            {r.role}: {r.status}
            {r.mode ? ` · ${r.mode}` : ""}
          </Badge>
        ))}
      </div>

      <div className="space-y-1">
        <div className="text-xs font-medium text-muted-foreground">{t(language, "act.multiAgent.blackboard")}</div>
        {run.blackboard.length > 0 ? (
          <div className="grid gap-1.5">
            {run.blackboard.map((item) => (
              <div key={item.artifact_id} className="rounded border border-border bg-background px-2.5 py-1.5 text-xs">
                <span className="font-medium">{item.author_role}</span> · {item.content.summary}
              </div>
            ))}
          </div>
        ) : (
          <div className="text-xs text-muted-foreground">{t(language, "act.multiAgent.empty")}</div>
        )}
      </div>

      {run.handoffs?.length ? (
        <details className="text-xs">
          <summary className="cursor-pointer font-medium text-muted-foreground">
            {t(language, "act.multiAgent.handoffs", { count: run.handoffs.length })}
          </summary>
          <ul className="m-0 mt-1 list-none space-y-0.5 p-0">
            {run.handoffs.map((handoff) => (
              <li key={handoff.sha256}>{`${handoff.from} → ${handoff.to} `}<code>{handoff.sha256.slice(0, 12)}</code></li>
            ))}
          </ul>
        </details>
      ) : null}

      {run.conflicts.length > 0 ? (
        <div className="space-y-1">
          <div className="text-xs font-medium text-muted-foreground">{t(language, "act.multiAgent.conflicts")}</div>
          {run.conflicts.map((conflict) => (
            <div key={conflict.conflict_id} className="rounded border border-amber-500/40 bg-amber-500/5 p-2 text-xs">
              <div>{`${conflict.claim_a} ↔ ${conflict.claim_b}`}</div>
              <div className="font-medium">{conflict.resolution}{conflict.rationale ? ` — ${conflict.rationale}` : ""}</div>
            </div>
          ))}
        </div>
      ) : null}

      {run.final_answer ? (
        <div className="rounded border border-border bg-background/70 p-2 text-xs">
          {run.final_answer}
        </div>
      ) : null}
    </div>
  );
}
