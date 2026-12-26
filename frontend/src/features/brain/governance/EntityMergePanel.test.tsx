import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { brainGovernanceApi, type EntityMergeCandidate } from "@/api/brainGovernance";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { fail, ok, renderPage } from "@/test/renderPage";
import { EntityMergePanel } from "./EntityMergePanel";

const CANDIDATE: EntityMergeCandidate = {
  canonical_id: "org-1",
  duplicate_id: "org-2",
  canonical_title: "한빛번역",
  duplicate_title: "한빛-번역",
  node_type: "Organization",
  workspace_id: "personal",
  decision: "review_candidate",
  rationale: "Exact canonical match.",
  signals: {
    exact_key_match: true,
    surface_similarity: 1,
    token_jaccard: 0,
    same_type: true,
    provenance_overlap: 0,
    relational_overlap: 0,
    temporal_proximity: 1,
    combined_score: 0.53,
    homonym_risk: true,
  },
};
const PAIR = { node_a: "org-3", node_b: "org-4", title_a: "새길", title_b: "새길번역", reason: "", created_at: "2026-12-24" };
const MERGE = {
  merge_id: "m1",
  workspace_id: "personal",
  canonical_id: "org-5",
  duplicate_id: "org-6",
  canonical_title: "가람",
  duplicate_title: "가람 인쇄",
  actor: "me",
  rationale: "",
  created_at: "2026-12-24T09:00:00",
};

afterEach(() => vi.restoreAllMocks());

function show() {
  vi.spyOn(brainGovernanceApi, "entityCandidates").mockResolvedValue(
    ok({ workspace_id: "personal", candidates: [CANDIDATE], recent_merges: [MERGE], rejected: [PAIR] }) as never,
  );
  renderPage(<EntityMergePanel language="ko" />);
}

it("lets a person say that two entities are different and take it back", async () => {
  const reject = vi.spyOn(brainGovernanceApi, "entityReject").mockResolvedValue(ok({ rejected: [] }) as never);
  const withdraw = vi.spyOn(brainGovernanceApi, "entityWithdrawRejection").mockResolvedValue(ok({ rejected: [] }) as never);
  show();
  expect(await screen.findByText("이름이 같습니다. 다른 대상일 수 있으니 확인해 주세요.")).toBeTruthy();
  expect(screen.getByText("가람 ← 가람 인쇄")).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "서로 다름" }));
  expect(reject).toHaveBeenCalledWith({ canonical_id: "org-1", duplicate_id: "org-2" });
  expect(screen.getByText("새길 ≠ 새길번역")).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "다시 제안하기" }));
  expect(withdraw).toHaveBeenCalledWith({ canonical_id: "org-3", duplicate_id: "org-4" });
});

it("says why a merge or a rollback was refused", async () => {
  vi.spyOn(brainGovernanceApi, "entityMerge").mockResolvedValue(fail("서로 다르다고 표시한 쌍입니다.", null, 422) as never);
  vi.spyOn(brainGovernanceApi, "entityRollback").mockResolvedValue({ ...fail("", null), error: undefined } as never);
  show();
  await userEvent.click(await screen.findByRole("button", { name: "병합 적용" }));
  expect((await screen.findByRole("alert")).textContent).toBe("서로 다르다고 표시한 쌍입니다.");
  await userEvent.click(screen.getByRole("button", { name: "병합 롤백" }));
  expect(await screen.findByText("처리하지 못했습니다.")).toBeTruthy();
});

it("sends both decisions to their routes", async () => {
  const calls = recordFetch(() => jsonResponse({ rejected: [] }));
  const body = { canonical_id: "org-1", duplicate_id: "org-2" };
  await brainGovernanceApi.entityReject(body);
  await brainGovernanceApi.entityWithdrawRejection(body);
  expect(JSON.stringify(calls)).toContain("/api/brain/entities/reject/withdraw");
  resetDispatcher();
});
