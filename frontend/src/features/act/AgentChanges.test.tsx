import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import type { AgentChange } from "@/api/client";
import { fail, ok, renderPage } from "@/test/renderPage";
import { AgentChanges } from "./AgentChanges";

const RUN: AgentChange = {
  run_id: "change-1",
  request: "보고서_9월.txt를 고쳐줘",
  state: "finished",
  reason: "",
  updated_ms: 1,
  can_undo: true,
  can_redo: false,
  needs_review: false,
  files: [{ path: "보고서_9월.txt", created: false, left: false }, { path: "보관함/요약.md", created: true, left: false }],
  outside: [],
};
const UNDONE: AgentChange = { ...RUN, state: "undone", can_undo: false, can_redo: true };
const ASKS: AgentChange = {
  ...RUN,
  state: "needs_review",
  reason: "interrupted",
  can_undo: false,
  needs_review: true,
  files: [{ path: "보고서_9월.txt", created: false, left: true }],
  outside: [
    { tool: "computer_click", tier: "A4", app: "com.apple.mail", window: "Inbox" },
    { tool: "deploy_project", tier: "A4", app: null, window: null },
  ],
};

function list(...answers: AgentChange[][]) {
  const read = vi.fn();
  for (const runs of answers) read.mockResolvedValueOnce(ok({ runs }));
  return read.mockResolvedValue(ok({ runs: answers.at(-1) }));
}

function show(language: "ko" | "en", agentChanges: unknown, decideAgentChange?: unknown) {
  return renderPage(<AgentChanges language={language} />, { language, api: { agentChanges, decideAgentChange } });
}

afterEach(() => vi.restoreAllMocks());

it("takes a finished run back and brings it back again", async () => {
  const user = userEvent.setup();
  const decide = vi.fn().mockResolvedValue(ok({ runs: [] }));
  show("ko", list([RUN], [UNDONE], [RUN]), decide);
  await user.click(await screen.findByRole("button", { name: "실행 전으로 되돌리기" }));
  await user.click(await screen.findByRole("button", { name: "변경 다시 적용" }));
  await screen.findByRole("button", { name: "실행 전으로 되돌리기" });
  expect(document.body.textContent).toContain("보관함/요약.md · 새로 만듦");
  expect(document.body.textContent).toContain("보고서_9월.txt · 고침");
  expect(decide.mock.calls).toEqual([["change-1", "undo"], ["change-1", "redo"]]);
});

it("shows the proof of a run", async () => {
  const agentChangeProof = vi.fn().mockResolvedValue(fail("gone", null, 404));
  renderPage(<AgentChanges language="ko" />, { language: "ko", api: { agentChanges: list([RUN]), agentChangeProof } });
  await userEvent.click(await screen.findByRole("button", { name: "실행 증명 확인" }));
  expect((await screen.findByRole("alert")).textContent).toContain("읽지 못했습니다");
  expect(agentChangeProof).toHaveBeenCalledWith("change-1");
});

it("says what could not be taken back and lets the person settle it", async () => {
  const user = userEvent.setup();
  const restored: AgentChange = { ...ASKS, state: "restored", needs_review: false };
  const decide = vi.fn().mockResolvedValue(ok({ runs: [] }));
  show("en", list([ASKS], [restored]), decide);
  expect(await screen.findByText("Needs your check")).toBeTruthy();
  const text = document.body.textContent;
  expect(text).toContain("The app stopped while this was running.");
  expect(text).toContain("보고서_9월.txt · not put back, changed by someone else");
  expect(text).toContain("clicked on the screen (com.apple.mail), deployed a project");
  await user.click(screen.getByRole("button", { name: "I checked it" }));
  expect(await screen.findByText("Put back")).toBeTruthy();
  expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Check proof"]);
});

it("reports a refusal", async () => {
  const user = userEvent.setup();
  const decide = vi.fn().mockResolvedValueOnce(fail("moved on", {}, 409)).mockResolvedValueOnce(fail("", {}, 500));
  show("en", list([RUN]), decide);
  await user.click(await screen.findByRole("button", { name: "Put back as before" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("moved on"));
  await user.click(screen.getByRole("button", { name: "Put back as before" }));
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("500"));
});

it("explains an empty list and one that could not be read", async () => {
  const { unmount } = show("en", list([]));
  expect(await screen.findByText(/has not changed anything yet/)).toBeTruthy();
  unmount();
  show("en", fail("down", { runs: [] }));
  expect(await screen.findByRole("alert")).toBeTruthy();
});
