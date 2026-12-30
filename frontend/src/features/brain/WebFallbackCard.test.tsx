import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { useConversationSession } from "./conversationSession";
import {
  parseWebResults,
  parseWebSearchOffer,
  WebFallbackOfferCard,
  WebFallbackResultsBlock,
  WebFallbackSessionBadge,
} from "./WebFallbackCard";

describe("WebFallbackCard parsers and UI", () => {
  beforeEach(() => {
    useConversationSession.getState().resetConversation();
  });

  it("parses valid web search offers and rejects non-suggested or empty payloads", () => {
    expect(parseWebSearchOffer(null)).toBeNull();
    expect(parseWebSearchOffer({ suggested: false, query: "abc" })).toBeNull();
    expect(parseWebSearchOffer({ suggested: true, query: "" })).toBeNull();
    expect(
      parseWebSearchOffer({
        web_search_offer: {
          suggested: true,
          query: "Rust 2026 edition",
          reason: "no_retrieved_evidence",
          policy_locked: true,
        },
      }),
    ).toEqual({
      suggested: true,
      query: "Rust 2026 edition",
      reason: "no_retrieved_evidence",
      policyLocked: true,
    });
    expect(
      parseWebSearchOffer({
        suggested: true,
        query: "Lattice AI",
        policyLocked: false,
      }),
    ).toEqual({
      suggested: true,
      query: "Lattice AI",
      reason: "insufficient_evidence",
      policyLocked: false,
    });
  });

  it("parses web results from arrays or nested objects and skips invalid rows", () => {
    expect(parseWebResults(null)).toEqual([]);
    expect(
      parseWebResults({
        web_results: [
          null,
          { title: "", url: "", snippet: "" },
          { citation_id: "web:1", title: "Docs", url: "https://example.com", snippet: "Snippet" },
          { url: "https://example.org" },
        ],
      }),
    ).toEqual([
      {
        source: "web",
        citationId: "web:1",
        title: "Docs",
        url: "https://example.com",
        snippet: "Snippet",
      },
      {
        source: "web",
        citationId: "web:4",
        title: "https://example.org",
        url: "https://example.org",
        snippet: "",
      },
    ]);
    expect(parseWebResults([{ title: "Plain", snippet: "Text" }])).toEqual([
      {
        source: "web",
        citationId: "web:1",
        title: "Plain",
        url: "",
        snippet: "Text",
      },
    ]);
  });

  it("lets the user edit the suggested query and run web fallback unless policy_locked", () => {
    const onRun = vi.fn();
    const { rerender } = render(
      <WebFallbackOfferCard
        language="ko"
        offer={{
          suggested: true,
          query: "초기 검색어",
          reason: "no_retrieved_evidence",
          policyLocked: false,
        }}
        streaming={false}
        onRunWebFallback={onRun}
      />,
    );

    const input = screen.getByTestId("web-fallback-query-input") as HTMLInputElement;
    const button = screen.getByTestId("web-fallback-run-btn") as HTMLButtonElement;
    expect(input.value).toBe("초기 검색어");
    expect(button.disabled).toBe(false);

    fireEvent.change(input, { target: { value: "수정된 검색어" } });
    fireEvent.click(button);
    expect(onRun).toHaveBeenCalledWith("수정된 검색어");

    rerender(
      <WebFallbackOfferCard
        language="en"
        offer={{
          suggested: true,
          query: "locked query",
          reason: "no_retrieved_evidence",
          policyLocked: true,
        }}
        streaming={false}
        onRunWebFallback={onRun}
      />,
    );
    const lockedBtn = screen.getByTestId("web-fallback-run-btn") as HTMLButtonElement;
    expect(lockedBtn.disabled).toBe(true);
    expect(lockedBtn.title).toContain("locked");
  });

  it("renders separated web results with source=web badge and handles items with or without url", () => {
    render(
      <WebFallbackResultsBlock
        language="ko"
        results={[
          {
            source: "web",
            citationId: "web:1",
            title: "Example",
            url: "https://example.com",
            snippet: "Result snippet",
          },
          {
            source: "web",
            citationId: "web:2",
            title: "No Link",
            url: "",
            snippet: "",
          },
        ]}
      />,
    );
    const badge = screen.getByTestId("web-source-badge");
    expect(badge.getAttribute("data-source")).toBe("web");
    expect(screen.getByRole("link", { name: "Example" }).getAttribute("href")).toBe("https://example.com");
    expect(screen.getByText("No Link")).toBeTruthy();
    expect(screen.getByText("Result snippet")).toBeTruthy();
  });

  it("shows the session web fallback badge when active and reverts to local_only on click", () => {
    const { rerender } = render(<WebFallbackSessionBadge language="ko" />);
    expect(screen.queryByTestId("web-fallback-session-badge")).toBeNull();

    useConversationSession.getState().setWebFallbackSession(true);
    rerender(<WebFallbackSessionBadge language="ko" />);
    const badge = screen.getByTestId("web-fallback-session-badge");
    expect(badge.textContent).toContain("웹 폴백 ON");

    fireEvent.click(badge);
    expect(useConversationSession.getState().webFallbackSession).toBe(false);
    expect(useConversationSession.getState().preferLocalOnly).toBe(true);
  });
});
