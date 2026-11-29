import { get, post } from "./base";

export type CommunityItem = {
  community_id: string;
  level: number;
  title: string;
  summary: string;
  member_count: number;
  member_ids: string[];
};

export type CommunitiesResponse = {
  communities: CommunityItem[];
  total?: number;
};

export type GlobalSearchCitation = {
  community_id: string;
  title: string;
  node_id: string;
  snippet: string;
};

export type GlobalSearchResponse = {
  answer: string;
  citations: GlobalSearchCitation[];
  communities_considered: number;
};

export const communitiesApi = {
  list: (params: { level?: number; limit?: number; recompute?: boolean } = {}) =>
    get<CommunitiesResponse>("/api/brain/communities", { communities: [] }, params),
  globalSearch: (query: string, opts: { level?: number; max_communities?: number } = {}) =>
    post<GlobalSearchResponse>(
      "/api/search/global",
      { query, ...opts },
      { answer: "", citations: [], communities_considered: 0 },
    ),
};
