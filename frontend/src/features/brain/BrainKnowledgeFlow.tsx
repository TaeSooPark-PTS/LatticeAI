import * as React from "react";
import {
  ArrowRight,
  Bot,
  CheckCircle2,
  Link2,
  MessageSquareText,
  MoreHorizontal,
  Network,
  SearchCheck,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";

import { t, type Language } from "@/i18n";
import type {
  BrainBrief,
  BrainProactiveAction,
  BrainProactiveActivity,
  IngestionState,
  KnowledgeGraphModel,
} from "./types";

function isActive(state: IngestionState | null) {
  return Boolean(state && state.stage !== "complete" && state.stage !== "error");
}

export function BrainMemoryAutomation({
  language,
  brief,
  activities,
  streaming,
  onAction,
  compact = false,
}: {
  language: Language;
  brief: BrainBrief;
  activities: BrainProactiveActivity[];
  streaming: boolean;
  onAction: (action: BrainProactiveAction) => void;
  compact?: boolean;
}) {
  const compactDetailsRef = React.useRef<HTMLDetailsElement>(null);
  const actions = brief.proactiveActions.slice(0, 3);
  const evidence = brief.evidence.filter((item) => item.value > 0).slice(0, 3);
  const focusTitle = brief.focus.title || t(language, "brain.brief.focus.empty");
  const closeCompactActions = () => {
    const details = compactDetailsRef.current!;
    details.removeAttribute("open");
    details.querySelector<HTMLElement>("summary")?.focus();
  };

  if (compact) {
    const primaryAction = actions[0];
    const actionCountClass = actions.length > 1 ? "has-more-actions" : actions.length === 1 ? "has-single-action" : "has-no-actions";
    return (
      <section
        className={`brain-memory-automation is-compact ${actionCountClass}`}
        data-testid="brain-automation-dock"
        aria-labelledby="brain-memory-automation-compact-title"
      >
        <div className="brain-automation-compact-head">
          <span className="brain-memory-automation-mark" aria-hidden="true"><Bot className="h-4 w-4" /></span>
          <span>
            <small>{t(language, "brain.automation.kicker")}</small>
            <strong id="brain-memory-automation-compact-title">{t(language, "brain.automation.title")}</strong>
          </span>
          {actions.length > 1 ? (
            <details
              ref={compactDetailsRef}
              className="brain-automation-more"
              data-testid="brain-automation-more"
              onKeyDown={(event) => {
                if (event.key !== "Escape") return;
                event.preventDefault();
                closeCompactActions();
              }}
            >
              <summary aria-label={t(language, "brain.automation.more")}>
                <MoreHorizontal className="h-4 w-4" aria-hidden="true" />
              </summary>
              <div className="brain-automation-more-popover">
                <header className="brain-automation-more-head">
                  <strong>{t(language, "brain.automation.title")}</strong>
                  <button
                    type="button"
                    aria-label={t(language, "brain.automation.close")}
                    onClick={closeCompactActions}
                  >
                    <X className="h-4 w-4" aria-hidden="true" />
                  </button>
                </header>
                <div className="brain-automation-actions">
                  {actions.map((action) => (
                    <button key={action.id} type="button" disabled={streaming} onClick={() => onAction(action)}>
                      <span className="brain-automation-action-icon" aria-hidden="true">{automationIcon(action.intent)}</span>
                      <span>
                        <strong>{t(language, action.labelKey)}</strong>
                        <small>{t(language, action.detailKey)}</small>
                      </span>
                      <em>{t(language, automationIntentKey(action.intent))}</em>
                      <ArrowRight className="h-4 w-4" aria-hidden="true" />
                    </button>
                  ))}
                </div>
                <div className="brain-automation-guard">
                  <ShieldCheck className="h-4 w-4" aria-hidden="true" />
                  <span>{t(language, "brain.automation.guard")}</span>
                </div>
                {activities.length ? (
                  <ol className="brain-automation-activity" aria-label={t(language, "brain.proactive.trail.aria")} aria-live="polite">
                    {activities.slice(0, 3).map((activity) => (
                      <li key={activity.id} data-status={activity.status}>
                        <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
                        <strong>{t(language, activity.labelKey)}</strong>
                        <span>{t(language, `brain.proactive.status.${activity.status}`)}</span>
                      </li>
                    ))}
                  </ol>
                ) : null}
              </div>
            </details>
          ) : null}
        </div>
        <span className="brain-automation-compact-focus" title={focusTitle}>{focusTitle}</span>
        {primaryAction ? (
          <button
            type="button"
            className="brain-automation-primary-action"
            disabled={streaming}
            onClick={() => onAction(primaryAction)}
          >
            <span aria-hidden="true">{automationIcon(primaryAction.intent)}</span>
            <span>
              <strong>{t(language, primaryAction.labelKey)}</strong>
              <small>{t(language, automationIntentKey(primaryAction.intent))}</small>
            </span>
            <ArrowRight className="h-4 w-4" aria-hidden="true" />
          </button>
        ) : <p className="brain-automation-empty">{t(language, "brain.automation.empty")}</p>}
      </section>
    );
  }

  return (
    <section className="brain-memory-automation" aria-labelledby="brain-memory-automation-title">
      <div className="brain-memory-automation-head">
        <div className="brain-memory-automation-mark" aria-hidden="true"><Bot className="h-5 w-5" /></div>
        <div>
          <span>{t(language, "brain.automation.kicker")}</span>
          <h2 id="brain-memory-automation-title">{t(language, "brain.automation.title")}</h2>
          <p>{t(language, "brain.automation.body")}</p>
        </div>
      </div>

      <div className="brain-automation-grounding">
        <Link2 className="h-4 w-4" aria-hidden="true" />
        <span>
          <small>{t(language, "brain.automation.basedOn")}</small>
          <strong>{focusTitle}</strong>
          {brief.focus.empty ? null : <em>{brief.focus.source}</em>}
        </span>
        {evidence.length ? (
          <div className="brain-automation-evidence" aria-label={t(language, "brain.brief.evidence.aria")}>
            {evidence.map((item) => (
              <span key={item.id} title={t(language, item.detailKey)}>
                <strong>{item.value}</strong> {t(language, item.labelKey)}
              </span>
            ))}
          </div>
        ) : null}
      </div>

      {actions.length ? (
        <div className="brain-automation-actions">
          {actions.map((action) => (
            <button key={action.id} type="button" disabled={streaming} onClick={() => onAction(action)}>
              <span className="brain-automation-action-icon" aria-hidden="true">{automationIcon(action.intent)}</span>
              <span>
                <strong>{t(language, action.labelKey)}</strong>
                <small>{t(language, action.detailKey)}</small>
              </span>
              <em>{t(language, automationIntentKey(action.intent))}</em>
              <ArrowRight className="h-4 w-4" aria-hidden="true" />
            </button>
          ))}
        </div>
      ) : (
        <p className="brain-automation-empty">{t(language, "brain.automation.empty")}</p>
      )}

      <div className="brain-automation-guard">
        <ShieldCheck className="h-4 w-4" aria-hidden="true" />
        <span>{t(language, "brain.automation.guard")}</span>
      </div>

      {activities.length ? (
        <ol className="brain-automation-activity" aria-label={t(language, "brain.proactive.trail.aria")} aria-live="polite">
          {activities.slice(0, 3).map((activity) => (
            <li key={activity.id} data-status={activity.status}>
              <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
              <strong>{t(language, activity.labelKey)}</strong>
              <span>{t(language, `brain.proactive.status.${activity.status}`)}</span>
            </li>
          ))}
        </ol>
      ) : null}
    </section>
  );
}

export function ConversationKnowledgeTrace({
  language,
  state,
  concepts,
  relationshipCount,
  onExploreBrain,
}: {
  language: Language;
  state: IngestionState | null;
  concepts: KnowledgeGraphModel["nodes"];
  relationshipCount: number;
  onExploreBrain: () => void;
}) {
  const active = isActive(state);
  return (
    <div className={`brain-conversation-trace ${active ? "is-active" : ""}`} role="status" aria-live="polite">
      <span className="brain-conversation-trace-source">
        <MessageSquareText className="h-4 w-4" aria-hidden="true" />
        {t(language, "brain.flow.conversation")}
      </span>
      <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
      <span className="brain-conversation-trace-memory">
        <Sparkles className="h-4 w-4" aria-hidden="true" />
        {state ? t(language, `brain.ingest.stage.${state.stage}.hint`) : t(language, "brain.flow.conversation.ready")}
      </span>
      <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
      <button type="button" onClick={onExploreBrain}>
        <Network className="h-4 w-4" aria-hidden="true" />
        <span>{concepts.slice(0, 3).map((concept) => concept.label).join(" · ") || t(language, "brain.flow.graph.empty.short")}</span>
        <small>{t(language, "brain.flow.relationships", { count: relationshipCount })}</small>
      </button>
    </div>
  );
}

function automationIcon(intent: BrainProactiveAction["intent"]) {
  if (intent === "delegate") return <Bot className="h-4 w-4" />;
  if (intent === "review") return <SearchCheck className="h-4 w-4" />;
  if (intent === "route") return <Network className="h-4 w-4" />;
  return <MessageSquareText className="h-4 w-4" />;
}

function automationIntentKey(intent: BrainProactiveAction["intent"]) {
  if (intent === "delegate") return "brain.automation.intent.delegate";
  if (intent === "review") return "brain.automation.intent.review";
  if (intent === "route") return "brain.automation.intent.route";
  return "brain.automation.intent.ask";
}
