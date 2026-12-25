import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { branchesApi, decisionsApi, type Decision } from "@/api/decisions";
import { fail, ok, renderPage } from "@/test/renderPage";
import { DecisionsPanel } from "./DecisionsPanel";

const PIN: Decision["evidence"][number] = {
  node_id: "doc-1",
  node_type: "Document",
  title: "한빛번역 견적서",
  excerpt: "장당 1,250만 원",
  quote: "",
  content_hash: "h",
  valid_from: "2026-01-01",
  valid_until: null,
  recorded_at: "2026-11-01T09:00:00",
  pinned_at: "2026-12-01T09:30:00",
  graph_revision: "4",
  outdated: false,
  hidden: false,
};

function decision(over: Partial<Decision> = {}, body: Partial<Decision["body"]> = {}): Decision {
  return {
    decision_id: "dec:1",
    workspace_id: "personal",
    owner: "me@fixture.local",
    mine: true,
    shared: false,
    status: "open",
    review_on: "2026-12-24",
    body: {
      title: "번역 업체 선정",
      options: ["한빛번역", "새길번역"],
      chosen: 0,
      reason: "납기를 지켰다",
      assumptions: ["단가가 그대로다", "분량은 300쪽이다"],
      expected: {
        statement: "1,250만 원을 넘지 않는다",
        probability: 70,
        target: { kind: "amount", comparator: "at_most", text: "1,250만 원", value: "12500000", unit: "KRW" },
      },
      review_on: "2026-12-24",
      ...body,
    },
    evidence: [PIN],
    replaces: null,
    replaced_by: null,
    node_id: "decision:ledger:1",
    created_at: "2026-12-01T09:30:00",
    intact: true,
    outcomes: [],
    comparison: null,
    ...over,
  };
}

function outcome(over: Partial<NonNullable<Decision["comparison"]>> = {}, note = ""): Partial<Decision> {
  const comparison = { came_true: false, basis: "measured" as const, wrong_assumptions: [1], ...over };
  return {
    status: "reviewed",
    comparison,
    outcomes: [{ sequence: 1, report: { note }, comparison, created_at: "2026-12-24T10:00:00", intact: true }],
  };
}

const UNMEASURED = { expected: { statement: "제때 끝난다", probability: 60 } };

function show(decisions: Decision[], options: Parameters<typeof renderPage>[1] = {}, due = 0) {
  vi.mocked(decisionsApi.list).mockResolvedValue(ok({ workspace_id: "personal", today: "2026-12-10", due, decisions }) as never);
  return renderPage(<DecisionsPanel />, options);
}

const button = (name: string | RegExp) => screen.getByRole("button", { name });
const field = (name: string | RegExp) => screen.getByLabelText(name);

beforeEach(() => {
  vi.spyOn(decisionsApi, "list");
  vi.spyOn(branchesApi, "list").mockResolvedValue(ok({ branches: [] }) as never);
  vi.spyOn(decisionsApi, "load").mockResolvedValue(ok({ ...decision(), evidence_now: ["changed"] }) as never);
  vi.spyOn(decisionsApi, "calibration").mockResolvedValue(ok(null) as never);
  vi.spyOn(decisionsApi, "record").mockResolvedValue(ok(decision()) as never);
  vi.spyOn(decisionsApi, "report").mockResolvedValue(ok(decision()) as never);
});
afterEach(() => vi.restoreAllMocks());

describe("recording a decision", () => {
  it("sends the choice, the evidence and a Korean date as they were typed", async () => {
    const hybridSearch = vi.fn().mockResolvedValue(ok({
      matches: [{ node_id: "doc-1", title: "한빛번역 견적서" }, { id: "doc-2" }, { title: "이름만" }],
    }));
    show([], { api: { hybridSearch } });
    expect(await screen.findByText("아직 기록한 결정이 없습니다.")).toBeTruthy();
    await userEvent.click(button("결정 남기기"));
    expect(button("기록하기")).toBeDisabled();
    await userEvent.type(field("무엇을 정하나요?"), "번역 업체 선정");
    await userEvent.type(field(/^선택지/), "한빛번역{Enter}새길번역");
    await userEvent.selectOptions(field("고른 것"), "새길번역");
    await userEvent.type(field("고른 이유"), "빠르다");
    await userEvent.type(field(/^맞다고 믿는 가정/), "단가가 그대로다");
    await userEvent.type(field(/^기대하는 결과/), "1,250만 원을 넘지 않는다");
    await userEvent.selectOptions(field("비교 방법"), "이하 (늦어도)");
    await userEvent.type(field(/^기준이 되는/), "1,250만 원");
    await userEvent.clear(field(/^그렇게 될 확률/));
    await userEvent.type(field(/^그렇게 될 확률/), "80");
    await userEvent.type(field("결과를 확인할 날"), "2026년 12월 24일");
    await userEvent.click(field("이 작업 공간의 다른 사람도 보기"));

    const search = field("근거: 기억에서 찾기");
    await userEvent.type(search, "{Enter}");
    expect(hybridSearch).not.toHaveBeenCalled();
    await userEvent.type(search, "견적{Enter}");
    await userEvent.click(await screen.findByRole("button", { name: "한빛번역 견적서 고르기" }));
    await userEvent.click(button("doc-2 고르기"));
    await userEvent.click(button("doc-2 빼기"));
    await userEvent.click(button("기록하기"));
    await waitFor(() => expect(decisionsApi.record).toHaveBeenCalledWith({
      title: "번역 업체 선정",
      options: ["한빛번역", "새길번역"],
      chosen: 1,
      reason: "빠르다",
      assumptions: ["단가가 그대로다"],
      expected: "1,250만 원을 넘지 않는다",
      probability: 80,
      target: { comparator: "at_most", text: "1,250만 원" },
      review_on: "2026년 12월 24일",
      evidence: [{ node_id: "doc-1" }],
      shared: true,
      replaces: null,
    }));
    await waitFor(() => expect(screen.queryByRole("form", { name: "결정 남기기" })).toBeNull());
  });

  it("keeps the form and says why when it is refused", async () => {
    vi.mocked(decisionsApi.record).mockResolvedValue(fail("날짜로 읽을 수 없습니다.", null, 422) as never);
    show([], { api: { hybridSearch: ok({ matches: [] }) } });
    await userEvent.click(button("결정 남기기"));
    await userEvent.type(field("근거: 기억에서 찾기"), "없는 것");
    await userEvent.click(button("근거: 찾기"));
    expect(await screen.findByText("찾은 자료가 없습니다.")).toBeTruthy();
    await userEvent.type(field("무엇을 정하나요?"), "가");
    await userEvent.type(field(/^선택지/), "나{Enter}다");
    await userEvent.type(field(/^기대하는 결과/), "라");
    await userEvent.type(field("결과를 확인할 날"), "내년쯤");
    await userEvent.click(button("기록하기"));
    expect(await screen.findByText("날짜로 읽을 수 없습니다.")).toBeTruthy();
    expect(vi.mocked(decisionsApi.record).mock.calls[0]![0].target).toBeNull();
    await userEvent.click(button("취소"));
    expect(button("결정 남기기")).toBeTruthy();
  });

  it("starts a replacement from the decision it replaces", async () => {
    show([decision()]);
    await userEvent.click(await screen.findByRole("button", { name: "새 결정으로 바꾸기" }));
    expect(screen.getByText("'번역 업체 선정'을(를) 바꾸는 결정")).toBeTruthy();
    expect(field("무엇을 정하나요?")).toHaveValue("번역 업체 선정");
    await userEvent.type(field(/^기대하는 결과/), "라");
    await userEvent.type(field("결과를 확인할 날"), "2027-01-31");
    await userEvent.click(button("기록하기"));
    await waitFor(() => expect(vi.mocked(decisionsApi.record).mock.calls[0]![0].replaces).toBe("dec:1"));
  });
});

describe("the ledger", () => {
  it("shows the evidence as it was and whether it changed", async () => {
    show([decision()]);
    await userEvent.click(await screen.findByRole("button", { name: "자세히" }));
    expect(screen.getByText("이유: 납기를 지켰다")).toBeTruthy();
    expect(screen.getByText("기준: 1,250만 원 이하 (늦어도)")).toBeTruthy();
    expect(screen.getByText(/2026-12-01 18:30 당시의 내용/)).toBeTruthy();
    expect(await screen.findByText("그 뒤에 바뀜")).toBeTruthy();
    await userEvent.click(button("접기"));
    expect(screen.queryByText("이유: 납기를 지켰다")).toBeNull();
  });

  it("names a colleague, a damaged record and evidence that may not be seen", async () => {
    vi.mocked(decisionsApi.load).mockResolvedValue(ok({ ...decision(), evidence_now: ["same", "missing"] }) as never);
    const hidden = { ...PIN, node_id: "doc-2", title: "", excerpt: "", hidden: true, outdated: true };
    show([decision(
      { mine: false, intact: false, evidence: [PIN, hidden] },
      { reason: "", assumptions: [], ...UNMEASURED },
    )]);
    expect(await screen.findByText("me@fixture.local 님의 결정")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("믿을 수 없습니다");
    await userEvent.click(button("자세히"));
    expect(screen.getByText("볼 권한이 없는 자료")).toBeTruthy();
    expect(screen.getByText(/이미 지난 내용/)).toBeTruthy();
    expect(await screen.findByText("그대로")).toBeTruthy();
    expect(screen.queryByRole("form")).toBeNull();
  });

  it("says when there is no evidence, no answer or nothing to show", async () => {
    show([decision({ evidence: [], status: "replaced" })]);
    await userEvent.click(await screen.findByRole("button", { name: "자세히" }));
    expect(screen.getByText("근거를 고르지 않은 결정입니다.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "새 결정으로 바꾸기" })).toBeNull();
  });

  it("reports a ledger that cannot be read", async () => {
    vi.mocked(decisionsApi.list).mockResolvedValue({ ...fail("", null), error: undefined } as never);
    renderPage(<DecisionsPanel />, { language: "en" });
    expect(await screen.findByText("The request could not be completed.")).toBeTruthy();
  });
});

describe("the real result", () => {
  it("asks for the amount when a decision is due and notes the wrong assumptions", async () => {
    show([decision({ status: "due" })], {}, 1);
    expect(await screen.findByText("결과를 적을 때가 된 결정 1개")).toBeTruthy();
    const form = within(screen.getByRole("form", { name: "실제 결과" }));
    expect(form.getByRole("button")).toBeDisabled();
    await userEvent.type(form.getByLabelText("실제 금액, 수량, 날짜"), "1,400만 원");
    await userEvent.click(form.getByLabelText("단가가 그대로다"));
    await userEvent.click(form.getByLabelText("분량은 300쪽이다"));
    await userEvent.click(form.getByLabelText("단가가 그대로다"));
    await userEvent.type(form.getByLabelText("메모"), "분량이 늘었다");
    await userEvent.click(form.getByRole("button", { name: "결과 남기기" }));
    await waitFor(() => expect(decisionsApi.report).toHaveBeenCalledWith("dec:1", {
      actual: "1,400만 원", note: "분량이 늘었다", wrong_assumptions: [1],
    }));
    await waitFor(() => expect(form.getByLabelText("메모")).toHaveValue(""));
  });

  it("asks yes or no when nothing was measured, and keeps the answer when it is refused", async () => {
    vi.mocked(decisionsApi.report).mockResolvedValue(fail("저장하지 못했습니다.", null) as never);
    show([decision({ status: "due" }, { ...UNMEASURED, assumptions: [] })]);
    await userEvent.click(await screen.findByLabelText("네"));
    await userEvent.click(screen.getByLabelText("아니요"));
    await userEvent.click(button("결과 남기기"));
    expect(await screen.findByText("저장하지 못했습니다.")).toBeTruthy();
    expect(decisionsApi.report).toHaveBeenCalledWith("dec:1", { happened: false, note: "", wrong_assumptions: [] });
    expect(screen.getByLabelText("아니요")).toBeChecked();
  });

  it("compares amounts, days and plain answers", async () => {
    const day = { kind: "day" as const, comparator: "at_most" as const, text: "2026년 12월 24일", day: "2026-12-24" };
    show([
      decision({ decision_id: "a", ...outcome({ difference: "1500000", difference_percent: "12" }, "분량이 늘었다") }),
      decision({ decision_id: "b", ...outcome({ came_true: true, difference: "-3" }) }, { expected: { statement: "끝난다", probability: 50, target: day } }),
      decision({ decision_id: "c", ...outcome({ came_true: true, difference: "5" }) }),
      decision({ decision_id: "d", ...outcome({ came_true: true, basis: "reported" }) }, UNMEASURED),
    ]);
    expect(await screen.findByText("기준과의 차이: 1,500,000 KRW (12%)")).toBeTruthy();
    expect(screen.getByText("분량이 늘었다")).toBeTruthy();
    expect(screen.getByText("기준과의 차이: -3일")).toBeTruthy();
    expect(screen.getByText("기준과의 차이: 5 KRW")).toBeTruthy();
    expect(screen.getAllByText("기대대로 됨")).toHaveLength(3);
    await userEvent.click(screen.getAllByRole("button", { name: "자세히" })[0]!);
    expect(screen.getByRole("button", { name: "결과 고쳐 적기" })).toBeTruthy();
    expect(screen.getAllByText("분량은 300쪽이다")[0]!.className).toContain("line-through");
  });
});
