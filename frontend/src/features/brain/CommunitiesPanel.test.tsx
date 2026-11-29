import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { communitiesApi } from "@/api/communities";
import { CommunitiesPanel } from "./CommunitiesPanel";

describe("CommunitiesPanel", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("renders Leiden communities, focuses member node, and executes global GraphRAG search", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const onFocusNode = vi.fn();
    vi.spyOn(communitiesApi, "list").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        communities: [
          { community_id: "c1", level: 0, title: "Retrieval Core", summary: "HNSW + BM25", member_count: 4, member_ids: ["node-1"] },
          { community_id: "c2", level: 0, title: "Empty Members", summary: "No sample", member_count: 0, member_ids: [] },
        ],
      },
    } as never);
    const globalSpy = vi.spyOn(communitiesApi, "globalSearch").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: { answer: "Unified synthesis answer", citations: [], communities_considered: 2 },
    } as never);

    render(
      <QueryClientProvider client={qc}>
        <CommunitiesPanel language="en" onFocusNode={onFocusNode} />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(screen.getByText("Retrieval Core")).toBeTruthy());
    await userEvent.click(screen.getByRole("button", { name: "node-1" }));
    expect(onFocusNode).toHaveBeenCalledWith("node-1");

    await userEvent.type(screen.getByPlaceholderText("Ask across all knowledge communities"), "How does HNSW work?");
    await userEvent.click(screen.getByRole("button", { name: "Global synthesis" }));
    await waitFor(() => expect(screen.getByText("Unified synthesis answer")).toBeTruthy());
    expect(globalSpy).toHaveBeenCalledWith("How does HNSW work?");
  });

  it("renders empty communities message in Korean", async () => {
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.spyOn(communitiesApi, "list").mockResolvedValue({ ok: true, status: 200, source: "live", data: { communities: [] } } as never);
    render(
      <QueryClientProvider client={qc}>
        <CommunitiesPanel language="ko" onFocusNode={() => {}} />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getByText("아직 감지된 커뮤니티가 없습니다.")).toBeTruthy());
  });
});
