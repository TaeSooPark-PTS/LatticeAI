import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import type { StepProofs } from "@/api/client";
import { fail, ok, renderPage } from "@/test/renderPage";
import { downloadJson } from "./actHelpers";
import { StepProof } from "./StepProof";

vi.mock("./actHelpers", () => ({ downloadJson: vi.fn() }));

const PROOF: StepProofs = {
  run_id: "change-1",
  intact: true,
  complete: true,
  steps: 3,
  unfinished: 0,
  unmet: 0,
  chain: { events: 9, head: "ab" },
  records: [],
};

async function check(language: "ko" | "en", load: () => Promise<unknown>) {
  renderPage(<StepProof load={load as never} name="change-1" language={language} />, { language, api: {} });
  await userEvent.click(screen.getByRole("button", { name: language === "ko" ? "실행 증명 확인" : "Check proof" }));
}

afterEach(() => vi.clearAllMocks());

it.each([
  ["ko", {}, ["3개", "바뀌지 않았습니다"]],
  ["ko", { unfinished: 1, unmet: 2, complete: false }, ["1개", "끝났는지", "2개", "결과"]],
  ["en", { unfinished: 1, unmet: 2, complete: false }, ["3 steps", "1 of them", "2 of them"]],
  ["ko", { steps: 0 }, ["기록할 단계가 없습니다"]],
] as const)("says in %s what the records come to", async (language, change, expected) => {
  await check(language, async () => ok({ ...PROOF, ...change }));
  const said = (await screen.findByRole("status")).textContent;
  for (const part of expected) expect(said).toContain(part);
});

it("saves the records so that someone else can check them", async () => {
  await check("ko", async () => ok(PROOF));
  await userEvent.click(await screen.findByRole("button", { name: "검증용 파일 저장" }));
  expect(downloadJson).toHaveBeenCalledWith(PROOF, "change-1-proof");
});

it("warns when a record was changed", async () => {
  await check("ko", async () => ok({ ...PROOF, intact: false }));
  expect((await screen.findByRole("alert")).textContent).toContain("바뀌었거나 빠졌습니다");
});

it.each([
  ["refused", async () => fail("down", null)],
  ["lost", async () => { throw new Error("down"); }],
])("says when the records cannot be read (%s)", async (_name, load) => {
  await check("en", load);
  expect((await screen.findByRole("alert")).textContent).toContain("could not be read");
});
