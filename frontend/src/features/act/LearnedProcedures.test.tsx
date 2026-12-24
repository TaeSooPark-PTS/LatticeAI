import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import { fail, ok, renderPage } from "@/test/renderPage";
import { LearnedProcedures } from "./LearnedProcedures";

const ROW = {
  procedure_id: "proc-1",
  title: "회의록_{1}월.txt를 보관함에 복사해줘",
  status: "active",
  usable: true,
  steps: [{ action: "read_file", args: { path: "회의록_{1}월.txt" } }],
  uses: 2,
  stops: 1,
  saved_llm_calls: 10,
};

function list(...answers: unknown[]) {
  const read = vi.fn();
  for (const rows of answers) read.mockResolvedValueOnce(ok({ procedures: rows }));
  return read.mockResolvedValue(ok({ procedures: answers.at(-1) }));
}

function show(language: "ko" | "en", learnedProcedures: unknown, switchProcedure?: unknown) {
  return renderPage(<LearnedProcedures language={language} />, { language, api: { learnedProcedures, switchProcedure } });
}

afterEach(() => vi.restoreAllMocks());

it("shows what an approved procedure does and saved, and stops and starts it", async () => {
  const user = userEvent.setup();
  const change = vi.fn().mockResolvedValue(ok({}));
  show("ko", list([ROW], [{ ...ROW, status: "paused" }], [ROW]), change);
  expect(await screen.findByText(ROW.title)).toBeTruthy();
  expect(document.body.textContent).toContain("사용 2번 · 아낀 모델 호출 10번 · 모델에게 넘긴 횟수 1번");
  expect(screen.getByText("사용 중")).toBeTruthy();
  await user.click(screen.getByRole("button", { name: "사용 멈추기" }));
  await user.click(await screen.findByRole("button", { name: "다시 사용하기" }));
  await screen.findByText("사용 중");
  expect(change.mock.calls).toEqual([["proc-1", "pause"], ["proc-1", "resume"]]);
});

it("offers no restart for a changed procedure and reports a refusal", async () => {
  const user = userEvent.setup();
  const rows = [{ ...ROW, usable: false }, { ...ROW, procedure_id: "proc-2", usable: false, status: "paused" }];
  const change = vi.fn().mockResolvedValueOnce(fail("changed", {}, 409)).mockResolvedValueOnce(fail("", {}, 500));
  show("en", list(rows), change);
  expect(await screen.findAllByText("Changed, not used")).toHaveLength(2);
  const buttons = screen.getAllByRole("button", { name: "Stop using" });
  expect(buttons).toHaveLength(1);
  await user.click(buttons[0]!);
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("changed"));
  await user.click(screen.getByRole("button", { name: "Stop using" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("500"));
});

it("explains an empty list", async () => {
  show("en", list([]));
  expect(await screen.findByText(/No approved procedure yet/)).toBeTruthy();
});

it("says when the list could not be read", async () => {
  show("en", fail("down", { procedures: [] }));
  expect(await screen.findByRole("alert")).toBeTruthy();
});
