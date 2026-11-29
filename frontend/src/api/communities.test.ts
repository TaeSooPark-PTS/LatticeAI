import { afterEach, describe, expect, it, vi } from "vitest";
import * as baseApi from "./base";
import { communitiesApi } from "./communities";

describe("communitiesApi", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("queries /api/brain/communities and /api/search/global", async () => {
    const getSpy = vi.spyOn(baseApi, "get").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: { communities: [{ community_id: "c0", level: 0, title: "Rust", summary: "Fast", size: 3, member_ids: ["n1"] }] },
    } as never);
    const postSpy = vi.spyOn(baseApi, "post").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: { answer: "Summary", citations: [], communities_considered: 1 },
    } as never);

    const listed = await communitiesApi.list({ level: 0, limit: 10 });
    expect(listed.data.communities).toHaveLength(1);
    expect(getSpy).toHaveBeenCalledWith("/api/brain/communities", { communities: [] }, { level: 0, limit: 10 });

    const defaultListed = await communitiesApi.list();
    expect(defaultListed.ok).toBe(true);

    const answer = await communitiesApi.globalSearch("architecture", { max_communities: 5 });
    expect(answer.data.answer).toBe("Summary");
    expect(postSpy).toHaveBeenCalledWith(
      "/api/search/global",
      { query: "architecture", max_communities: 5 },
      { answer: "", citations: [], communities_considered: 0 },
    );

    await communitiesApi.globalSearch("simple");
  });
});
