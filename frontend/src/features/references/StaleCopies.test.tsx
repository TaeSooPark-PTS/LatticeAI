import { act, fireEvent, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ApiResult } from "@/api/base";
import { referencesApi, type StaleCopies as Found, type StaleCopy } from "@/api/references";
import { useAppStore } from "@/store/appStore";
import { fail, ok as answered, renderPage } from "@/test/renderPage";
import { StaleCopies } from "./StaleCopies";
import { RETRY_MS, useStaleCopies } from "./useStaleCopies";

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

it("names a canvas and an untitled file, an unknown change and how many more there are", async () => {
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok({
    ...found(4, copy({ derived_title: "", state: "renamed" }), copy({ derived_kind: "canvas", derived_id: "main", derived_title: "Board" })), total: 5,
  })).mockImplementation(never);
  renderPage(<StaleCopies />, { language: "en" });
  await settle();
  const card = screen.getByTestId("stale-copies");
  expect(card.textContent).toContain("“Sales log” now says something else (1 places).");
  expect(card.textContent).toContain("Knowledge canvas");
  expect(card.textContent).toContain("And 3 more places.");
  expect(screen.getAllByRole("button", { name: /^Stop checking/ }).map((button) => button.getAttribute("aria-label"))).toEqual(["Stop checking the sources of decks/sales.pptx"]);
});

it("keeps what it shows when nothing is new, and settles without a list", async () => {
  let answer: (value: unknown) => void = () => undefined;
  const same = found(4, copy());
  vi.spyOn(referencesApi, "stale").mockResolvedValueOnce(ok(same)).mockResolvedValueOnce(ok(found(4, copy())))
    .mockImplementation(() => new Promise((resolve) => { answer = resolve as never; }));
  const keep = vi.spyOn(referencesApi, "keep").mockResolvedValue(ok({ kept: 1 }));
  const { result, unmount } = renderHook(() => useStaleCopies());
  const early = result.current.keep;
  await settle();
  expect(result.current.found).toBe(same);
  await act(async () => { await early(copy()); });
  expect(keep).toHaveBeenCalledWith(copy(), 0);
  unmount();
  await act(async () => answer(ok(found(9))));
  expect(result.current.found).toBe(same);
});
