import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ApiResult } from "@/api/base";
import { referencesApi, type StaleCopies as Found, type StaleCopy } from "@/api/references";
import { useAppStore } from "@/store/appStore";
import { fail, ok as answered, renderPage } from "@/test/renderPage";
import { StaleCopies } from "./StaleCopies";
import { RETRY_MS } from "./useStaleCopies";

const copy = (extra: Partial<StaleCopy> = {}): StaleCopy => ({
  workspace: "personal", derived_kind: "file", derived_id: "decks/sales.pptx", derived_title: "Sales", place: "slide 2: 1",
  source_id: "n1", source_title: "Sales log", state: "changed", ...extra,
});
const found = (version: number, ...references: StaleCopy[]): Found => ({ references, total: references.length, version });

const ok = <T,>(data: T) => answered(data) as ApiResult<T>;
const never = () => new Promise<never>(() => undefined);
const settle = (ms = 0) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  useAppStore.setState({ language: "en", workspaceId: null });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("shows nothing while every copy is current, and the copy as soon as its source changes", async () => {
  let answer: (value: unknown) => void = () => undefined;
  const stale = vi.spyOn(referencesApi, "stale")
    .mockResolvedValueOnce(ok(found(3)))
    .mockImplementationOnce(() => new Promise((resolve) => { answer = resolve as never; }))
    .mockImplementation(never);
  renderPage(<StaleCopies />, { language: "en" });
  await settle();
  expect(screen.queryByTestId("stale-copies")).toBeNull();
  expect(stale.mock.calls.map(([after]) => after)).toEqual([null, 3]);
  await act(async () => answer(ok(found(4, copy(), copy({ place: "slide 3: 1" }), copy({ source_id: "n2", source_title: null, state: "missing" })))));
  expect(screen.getByTestId("stale-copies").textContent).toContain("“Sales log” now says something else (2 places).");
  expect(screen.getByTestId("stale-copies").textContent).toContain("“A source you cannot see” is gone (1 places).");
  expect(stale).toHaveBeenLastCalledWith(4, expect.any(AbortSignal));
});

it("keeps a copy as it is and stops checking a document only when asked", async () => {
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok(found(4, copy()))).mockImplementationOnce(never)
    .mockResolvedValueOnce(ok(found(5, copy()))).mockImplementationOnce(never)
    .mockResolvedValueOnce(ok(found(6))).mockImplementation(never);
  const keep = vi.spyOn(referencesApi, "keep").mockResolvedValue(fail("changed again", { kept: 0 }, 409) as never);
  const forget = vi.spyOn(referencesApi, "forget").mockResolvedValue(ok({ forgotten: true }));
  renderPage(<StaleCopies />, { language: "en" });
  await settle();
  fireEvent.click(screen.getByRole("button", { name: "Keep what Sales took from “Sales log”" }));
  await settle();
  expect(keep).toHaveBeenCalledWith(copy(), 4);
  expect(screen.getByRole("alert").textContent).toContain("changed again");
  fireEvent.click(screen.getByRole("button", { name: "Stop checking the sources of Sales" }));
  await settle();
  expect(forget).toHaveBeenCalledWith(copy());
  expect(screen.queryByTestId("stale-copies")).toBeNull();
});

it("tries again later when the app does not answer, and stops listening when it is closed", async () => {
  const stale = vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(fail("away", found(0), 0) as never).mockImplementation(never);
  const { unmount } = renderPage(<StaleCopies />, { language: "en" });
  await settle();
  expect(stale).toHaveBeenCalledTimes(1);
  await settle(RETRY_MS);
  expect(stale).toHaveBeenCalledTimes(2);
  const signal = stale.mock.lastCall![1]!;
  unmount();
  expect(signal.aborted).toBe(true);
  await settle(RETRY_MS);
  expect(stale).toHaveBeenCalledTimes(2);
});
