import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { asOfApi, type AsOfAnswer, type AsOfFact } from "@/api/asOf";
import { jsonResponse, recordFetch, resetDispatcher } from "@/test/apiClientHarness";
import { fail, ok, renderPage } from "@/test/renderPage";
import { AsOfPanel } from "./AsOfPanel";

const fact = (node_id: string, title: string, more: Partial<AsOfFact> = {}): AsOfFact => ({
  node_id, title, node_type: "Claim", summary: "", valid_from: "2026-01-01", valid_until: null, recorded_at: "2026-01-05T09:00:00", ...more,
});
const FIRM = fact("firm", "한빛번역", { valid_from: null, summary: "번역 회사" });
const PRICE = fact("price", "계약 금액은 1,250만 원", { summary: "계약 금액은 1,250만 원" });
const OTHER = fact("other", "계약 금액은 1,300만 원");

const FOUND: AsOfAnswer = {
  terms: ["계약"],
  valid_at: "2026-03-01T23:59:59",
  known_at: "2026-04-01T23:59:59",
  answer: {
    direct: [FIRM, PRICE],
    paths: [{ facts: [FIRM, PRICE], links: [{ from: "firm", to: "price", relation: "HAS" }] }],
    conflicts: [{ kind: "numbers", left: PRICE, right: OTHER }],
    left_out: [
      { fact: fact("gone", "임시 대행", { valid_until: "2026-02-01" }), why: "ended", replaced_by: null },
      { fact: fact("plan", "새 계약", { valid_from: "2026-05-01" }), why: "not_yet_valid", replaced_by: null },
      { fact: fact("undated", "메모", { valid_from: null }), why: "not_yet_valid", replaced_by: null },
      { fact: fact("former", "옛 금액", { valid_from: null }), why: "replaced", replaced_by: "price" },
    ],
    learned_later: [fact("late", "정정한 금액", { recorded_at: "2026-06-01" })],
  },
};

afterEach(() => vi.restoreAllMocks());

const field = (name: RegExp) => screen.getByLabelText(name);
const button = () => screen.getByRole("button", { name: "묻기" });

it("asks with both days and shows evidence, disagreement and what was left out", async () => {
  const ask = vi.spyOn(asOfApi, "ask").mockResolvedValue(ok(FOUND) as never);
  renderPage(<AsOfPanel language="ko" />);
  expect(button()).toBeDisabled();
  await userEvent.type(field(/^질문/), "계약 금액은?");
  await userEvent.type(field(/^언제의/), "2026년 3월 1일");
  await userEvent.type(field(/^언제까지/), "2026년 4월 1일");
  await userEvent.click(button());
  expect(await screen.findByText("2026-03-01 기준 · 2026-04-01까지 저장한 내용만")).toBeTruthy();
  expect(ask.mock.calls[0]![0]).toEqual({ question: "계약 금액은?", valid_at: "2026년 3월 1일", known_at: "2026년 4월 1일" });
  expect(screen.getByText("한빛번역 → 계약 금액은 1,250만 원")).toBeTruthy();
  expect(screen.getAllByText("2026-01-01부터 · 2026-01-05 저장").length).toBeGreaterThan(0);
  expect(screen.getByText(/^계약 금액은 1,300만 원 · /)).toBeTruthy();
  expect(within(screen.getByRole("region", { name: "서로 어긋나는 내용" })).getByText("같은 이야기인데 숫자가 다릅니다.")).toBeTruthy();
  expect(screen.getByText("2026-02-01에 끝남")).toBeTruthy();
  expect(screen.getByText("2026-05-01부터 사실")).toBeTruthy();
  expect(screen.getByText("언제부터인지 적혀 있지 않아 저장한 날(2026-01-05)부터로 봄")).toBeTruthy();
  expect(screen.getByText("새 내용으로 바뀜")).toBeTruthy();
  expect(screen.getByText("2026-06-01 저장")).toBeTruthy();
});

it("says when nothing fits and why a day was refused", async () => {
  const nothing = { ...FOUND, known_at: null, answer: { direct: [], paths: [], conflicts: [], left_out: [], learned_later: [] } };
  vi.spyOn(asOfApi, "ask")
    .mockResolvedValueOnce(ok(nothing) as never)
    .mockResolvedValueOnce(fail("날짜로 읽지 못했습니다.", null, 422) as never)
    .mockResolvedValueOnce(fail("", null) as never);
  renderPage(<AsOfPanel language="ko" />);
  await userEvent.type(field(/^질문/), "계약{Enter}");
  expect(await screen.findByText("그날 기준으로 맞는 내용이 없습니다.")).toBeTruthy();
  await userEvent.click(button());
  expect((await screen.findByRole("alert")).textContent).toBe("날짜로 읽지 못했습니다.");
  await userEvent.click(button());
  expect(await screen.findByText("답을 찾지 못했습니다.")).toBeTruthy();
});

it("posts the question to its route", async () => {
  const calls = recordFetch(() => jsonResponse(FOUND));
  await asOfApi.ask({ question: "계약" });
  expect(JSON.stringify(calls)).toContain("/api/brain/as-of/ask");
  resetDispatcher();
});
