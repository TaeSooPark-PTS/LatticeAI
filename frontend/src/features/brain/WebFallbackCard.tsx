import * as React from "react";
import { Globe, RotateCcw } from "lucide-react";

import { t, type Language } from "@/i18n";
import { isRecord, textValue } from "./brainDataReaders";
import { useConversationSession } from "./conversationSession";
import type { MessageWebResult, MessageWebSearchOffer } from "./types";

export function parseWebSearchOffer(value: unknown): MessageWebSearchOffer | null {
  if (!isRecord(value)) return null;
  const candidate = isRecord(value.web_search_offer) ? value.web_search_offer : value;
  if (candidate.suggested !== true) return null;
  const query = textValue(candidate, ["query"]);
  if (!query) return null;
  return {
    suggested: true,
    query,
    reason: textValue(candidate, ["reason"], "insufficient_evidence"),
    policyLocked: candidate.policy_locked === true || candidate.policyLocked === true,
  };
}

export function parseWebResults(value: unknown): MessageWebResult[] {
  const rows = Array.isArray(value)
    ? value
    : isRecord(value) && Array.isArray(value.web_results)
      ? value.web_results
      : [];
  return rows.flatMap((entry, index): MessageWebResult[] => {
    if (!isRecord(entry)) return [];
    const title = textValue(entry, ["title"]);
    const url = textValue(entry, ["url"]);
    const snippet = textValue(entry, ["snippet"]);
    if (!title && !url && !snippet) return [];
    return [{
      source: "web",
      citationId: textValue(entry, ["citation_id", "citationId"], `web:${index + 1}`),
      title: title || url,
      url,
      snippet,
    }];
  });
}

export function WebFallbackOfferCard({
  language,
  offer,
  streaming,
  onRunWebFallback,
}: {
  language: Language;
  offer: MessageWebSearchOffer;
  streaming: boolean;
  onRunWebFallback: (query: string) => void;
}) {
  const [query, setQuery] = React.useState(offer.query);
  React.useEffect(() => {
    setQuery(offer.query);
  }, [offer.query]);

  const trimmed = query.trim();
  const disabled = offer.policyLocked || streaming || !trimmed;
  const tooltip = offer.policyLocked ? t(language, "brain.webFallback.lockedTooltip") : undefined;

  return (
    <div className="brain-web-fallback-offer" data-testid="web-fallback-offer">
      <label className="brain-web-fallback-label">
        <span>{t(language, "brain.webFallback.queryLabel")}</span>
        <input
          type="text"
          data-testid="web-fallback-query-input"
          value={query}
          disabled={offer.policyLocked || streaming}
          onChange={(event) => setQuery(event.target.value)}
        />
      </label>
      <button
        type="button"
        className="brain-web-fallback-btn"
        data-testid="web-fallback-run-btn"
        disabled={disabled}
        title={tooltip}
        onClick={() => onRunWebFallback(trimmed)}
      >
        <Globe className="h-3.5 w-3.5" aria-hidden="true" />
        {t(language, "brain.webFallback.action")}
      </button>
    </div>
  );
}

export function WebFallbackResultsBlock({
  language,
  results,
}: {
  language: Language;
  results: MessageWebResult[];
}) {
  return (
    <div className="brain-web-results" data-testid="web-fallback-results">
      <span className="brain-web-source-badge" data-testid="web-source-badge" data-source="web">
        <Globe className="h-3 w-3" aria-hidden="true" />
        {t(language, "brain.webFallback.sourceBadge")}
      </span>
      <p className="brain-web-isolated-note">{t(language, "brain.webFallback.isolatedNote")}</p>
      <ul className="brain-web-results-list">
        {results.map((item) => (
          <li key={item.citationId}>
            <strong>[{item.citationId}]</strong>{" "}
            {item.url ? (
              <a href={item.url} target="_blank" rel="noreferrer noopener">
                {item.title}
              </a>
            ) : (
              <span>{item.title}</span>
            )}
            {item.snippet ? <p>{item.snippet}</p> : null}
          </li>
        ))}
      </ul>
    </div>
  );
}

export function WebFallbackSessionBadge({ language }: { language: Language }) {
  const webFallbackSession = useConversationSession((state) => state.webFallbackSession);
  const setWebFallbackSession = useConversationSession((state) => state.setWebFallbackSession);
  const setPreferLocalOnly = useConversationSession((state) => state.setPreferLocalOnly);

  if (!webFallbackSession) return null;

  return (
    <button
      type="button"
      className="brain-web-fallback-badge"
      data-testid="web-fallback-session-badge"
      aria-label={t(language, "brain.webFallback.sessionBadgeAria")}
      onClick={() => {
        setWebFallbackSession(false);
        setPreferLocalOnly(true);
      }}
    >
      <Globe className="h-3 w-3" aria-hidden="true" />
      <span>{t(language, "brain.webFallback.sessionBadge")}</span>
      <RotateCcw className="h-3 w-3" aria-hidden="true" />
    </button>
  );
}
