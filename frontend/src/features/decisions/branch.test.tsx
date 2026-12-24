import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { branchesApi, type BranchOutcome, type BranchView } from "@/api/decisions";
import { fail, ok, renderPage } from "@/test/renderPage";
import { BranchPanel } from "./BranchPanel";

const NODE = { node_type: "Document", steps: 0, through: "", relation: "" };

const OUTCOME: BranchOutcome = {
  effects: [
    { name: "인건비", unit: "KRW", base: "187500000", changed: "250000000", difference: "62500000", percent: "33.33" },
    { name: "하루 분량", unit: "쪽", base: "30", changed: "30", difference: "0", percent: "0" },
    { name: "배수", unit: "", base: "0", changed: "2", difference: "2", percent: null },
  ],
  schedule: [{ name: "번역", base_start: "2026-12-24", base_end: "2027-01-02", changed_start: "2026-12-24", changed_end: "2027-01-07", days: 5 }],
  impact: {
    assumed_false: [{ ...NODE, node_id: "doc-1", title: "견적서" }],
    affected: [{ ...NODE, node_id: "d-1", title: "번역 업체 선정", steps: 1 }],
    truncated: true,
  },
};

const VIEW: BranchView = {
  saved: {
    scenario_id: "branch:1",
    workspace_id: "personal",
    owner: "me",
    title: "분량이 늘면",
    parent_id: null,
    created_at: "2026-12-01T09:00:00",
    branch: {
      variables: [{ name: "분량", base: "300쪽", changed: "450쪽" }],
      formulas: [{ name: "인건비", expression: "총 기간 * 50만 원" }],
      tasks: [{ name: "감수", days: "5일", after: ["번역", "편집"] }],
      start: "2026-12-24",
      assumed_false: ["doc-1"],
    },
  },
  outcome: OUTCOME,
};

const button = (name: string) => screen.getByRole("button", { name });
const field = (name: string) => screen.getByLabelText(name);

beforeEach(() => {
  vi.spyOn(branchesApi, "list").mockResolvedValue(ok({ branches: [] }) as never);
  vi.spyOn(branchesApi, "simulate").mockResolvedValue(ok(OUTCOME) as never);
  vi.spyOn(branchesApi, "save").mockResolvedValue(ok(VIEW) as never);
  vi.spyOn(branchesApi, "load").mockResolvedValue(ok(VIEW) as never);
});
afterEach(() => vi.restoreAllMocks());

describe("what-if branches", () => {
  it("sends what was typed and shows every effect", async () => {
    renderPage(<BranchPanel />);
    await userEvent.type(field("값 1번 이름"), "분량");
    await userEvent.type(field("값 1번 지금"), "300쪽");
    await userEvent.type(field("값 1번 만약"), "450쪽");
    await userEvent.click(button("값 추가"));
    await userEvent.type(field("값 2번 이름"), "가");
    await userEvent.clear(field("값 2번 이름"));
    await userEvent.click(button("값 2번 빼기"));
    await userEvent.click(button("값 추가"));
    await userEvent.click(button("계산식 추가"));
    await userEvent.type(field("계산식 1번 이름"), "인건비");
    await userEvent.type(field("계산식 1번 식"), "총 기간 * 50만 원");
    expect(screen.queryByLabelText("일정을 시작하는 날")).toBeNull();
    await userEvent.click(button("일정 추가"));
    await userEvent.type(field("일정 1번 이름"), "감수");
    await userEvent.type(field("일정 1번 기간"), "5일");
    await userEvent.type(field("일정 1번 먼저 끝나야 할 일"), "번역, 편집");
    await userEvent.type(field("일정을 시작하는 날"), "2026년 12월 24일");
    await userEvent.click(button("계산하기"));
    expect(await screen.findByText("250,000,000 KRW")).toBeTruthy();
    expect(branchesApi.simulate).toHaveBeenCalledWith({
      branch: { ...VIEW.saved.branch, start: "2026년 12월 24일", assumed_false: [] },
    });
    expect(screen.getByText("62,500,000 KRW (33.33%)")).toBeTruthy();
    expect(screen.getByText("0 쪽")).toBeTruthy();
    expect(screen.getByText("2026-12-24 ~ 2027-01-07")).toBeTruthy();
    expect(screen.getByText("5일")).toBeTruthy();
    expect(screen.getByText("번역 업체 선정")).toBeTruthy();
    expect(screen.getByText("더 있지만 여기까지만 보여 줍니다.")).toBeTruthy();
    await userEvent.click(button("값 2번 빼기"));
    expect(screen.queryByTestId("branch-outcome")).toBeNull();
  });

  it("opens a saved scenario and saves the change as a branch of it", async () => {
    vi.mocked(branchesApi.list).mockResolvedValue(ok({ branches: [VIEW.saved] }) as never);
    renderPage(<BranchPanel />);
    await userEvent.selectOptions(await screen.findByLabelText("저장한 시나리오"), "분량이 늘면");
    await waitFor(() => expect(field("일정 1번 먼저 끝나야 할 일")).toHaveValue("번역, 편집"));
    expect(button("견적서 빼기")).toBeTruthy();
    await userEvent.type(field("시나리오 이름"), " 2");
    await userEvent.click(button("저장"));
    await waitFor(() => expect(branchesApi.save).toHaveBeenCalledWith({
      title: "분량이 늘면 2", parent_id: "branch:1", branch: VIEW.saved.branch,
    }));
    await waitFor(() => expect(field("저장한 시나리오")).toBeEnabled());
    await userEvent.selectOptions(field("저장한 시나리오"), "새 시나리오");
    expect(field("시나리오 이름")).toHaveValue("");
    expect(field("값 1번 이름")).toHaveValue("");
  });

  it("explains a refusal and says when nothing rests on the assumption", async () => {
    vi.mocked(branchesApi.simulate).mockResolvedValueOnce(fail("단위가 달라 계산할 수 없습니다.", null, 422) as never)
      .mockResolvedValueOnce(ok({ effects: [], schedule: [], impact: { ...OUTCOME.impact, affected: [], truncated: false } }) as never)
      .mockResolvedValueOnce(ok({ effects: [], schedule: [], impact: { assumed_false: [], affected: [], truncated: false } }) as never);
    renderPage(<BranchPanel />, {
      language: "en",
      api: { hybridSearch: ok({ matches: [{ node_id: "doc-1", title: "Quote" }] }) },
    });
    await userEvent.click(button("Compute"));
    expect((await screen.findByRole("alert")).textContent).toBe("단위가 달라 계산할 수 없습니다.");
    await userEvent.type(field("Knowledge to assume wrong: Search your memory"), "quote{Enter}");
    await userEvent.click(await screen.findByRole("button", { name: "Choose Quote" }));
    await userEvent.click(button("Compute"));
    expect(await screen.findByText("Nothing else rests on this.")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    await userEvent.click(button("Compute"));
    await waitFor(() => expect(screen.queryByText("Worth another look")).toBeNull());
  });
});
