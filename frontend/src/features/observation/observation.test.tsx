import { act as settle, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as base from "@/api/base";
import { memoryReviewsApi, observationApi, type ObservationItem, type ObservationOverview } from "@/api/observation";
import { MemoryReviews } from "@/features/review/MemoryReviews";
import * as page from "@/test/renderPage";
import { ObservationCard } from "./ObservationCard";
import ObservationPanel from "./ObservationPanel";

const { renderPage } = page;
const ok = (data: unknown) => page.ok(data) as never;
const fail = (text: string, data: unknown, status?: number) => page.fail(text, data, status) as never;
const off = { screen: false, clipboard: false, terminal: false, browser: false, chat: false, hours: 24, excluded: ["Bank"], consolidate: true };
const overview = (change: Partial<ObservationOverview> = {}): ObservationOverview => ({
  settings: off, counts: {}, last: {}, clipboard: "ready", accessibility: "granted", screen_recording: "granted", ...change,
});
const item = (change: Partial<ObservationItem> = {}): ObservationItem => ({
  id: 7, source: "terminal", kind: "text", app: "", text: "ls 보고서", times: 1, first_ms: 1, last_ms: 1, expires_ms: 1_798_000_000_000, ...change,
});
const press = (name: string | RegExp) => settle(async () => { fireEvent.click(screen.getByRole("button", { name })); });
const tick = (name: string | RegExp) => settle(async () => { fireEvent.click(screen.getByRole("checkbox", { name })); });

const show = async (seen: ObservationOverview, language: "en" | "ko" = "en") => {
  vi.spyOn(observationApi, "overview").mockResolvedValue(ok(seen));
  renderPage(<ObservationPanel />, { language });
  await screen.findAllByRole("checkbox");
};

let change: ReturnType<typeof vi.spyOn>;
let items: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  change = vi.spyOn(observationApi, "change").mockResolvedValue(ok(overview()));
  items = vi.spyOn(observationApi, "items").mockResolvedValue(ok({ items: [] }));
});
afterEach(() => vi.restoreAllMocks());

describe("what this device notices", () => {
  it("asks for nothing before the card is opened and tells who may use it", async () => {
    const asked = vi.spyOn(observationApi, "overview").mockResolvedValue(fail("no", {}, 403));
    renderPage(<ObservationCard />, { language: "en" });
    expect(asked).not.toHaveBeenCalled();
    await press("Remember for a day: Manage");
    expect((await screen.findByRole("alert")).textContent).toContain("Only an administrator");
    await press("Remember for a day: Close");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("starts with every source off and turns on only the one that is chosen", async () => {
    await show(overview());
    for (const name of ["Screen", "Copied text", "Terminal commands", "Browser", "Use in chat"]) {
      expect((screen.getByRole("checkbox", { name }) as HTMLInputElement).checked).toBe(false);
    }
    expect(screen.queryByText(/ltcai stream hook/)).toBeNull();
    await tick("Copied text");
    expect(change).toHaveBeenCalledWith({ clipboard: true });
  });

  it("lets the chat use what was kept only after that is chosen, and tells what stays", async () => {
    await show(overview());
    expect(screen.getByText(/Answers stay in the conversation/)).toBeTruthy();
    await tick("Use in chat");
    expect(change).toHaveBeenCalledWith({ chat: true });
  });

  it("tells what is missing and what happened last", async () => {
    await show(overview({
      settings: { ...off, screen: true, clipboard: true, terminal: true, browser: true },
      last: { screen: "unavailable", terminal: "dropped" },
      clipboard: "blocked", accessibility: "not_granted", screen_recording: "not_granted",
    }), "ko");
    expect(screen.getByText(/손쉬운 사용, 화면 기록/)).toBeTruthy();
    expect(screen.getByText("운영체제에서 권한을 허용해야 합니다: 손쉬운 사용")).toBeTruthy();
    expect(screen.getByText(/읽지 못하게 막고/)).toBeTruthy();
    expect(screen.getByText(/비밀로 보이거나/)).toBeTruthy();
    expect(screen.getByText(/ltcai stream hook zsh/)).toBeTruthy();
    await tick("화면");
    expect(change).toHaveBeenCalledWith({ screen: false });
  });

  it("changes the time, the exclusions and the idle work", async () => {
    await show(overview());
    const hours = screen.getByLabelText(/Keep for/);
    fireEvent.change(hours, { target: { value: "25" } });
    expect((screen.getByRole("button", { name: "Save" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(hours, { target: { value: "2" } });
    fireEvent.change(screen.getByLabelText(/to skip/), { target: { value: "Bank\nHR" } });
    change.mockResolvedValueOnce(fail("", {}));
    await press("Save");
    expect(change).toHaveBeenCalledWith({ hours: 2, excluded: ["Bank", "HR"] });
    expect(screen.getByRole("alert")).toBeTruthy();
    await tick(/machine is idle/);
    expect(change).toHaveBeenLastCalledWith({ consolidate: false });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("finds kept texts and deletes one or all", async () => {
    items.mockResolvedValue(ok({ items: [item(), item({ id: 8, source: "browser", app: "Safari", text: "계획" })] }));
    const forget = vi.spyOn(observationApi, "forget").mockResolvedValue(ok({ deleted: 1 }));
    const clear = vi.spyOn(observationApi, "clear").mockResolvedValue(ok({ deleted: 2 }));
    await show(overview());
    expect(await screen.findByText(/Browser · Safari · Deleted at/)).toBeTruthy();
    await settle(async () => { fireEvent.change(screen.getByRole("searchbox"), { target: { value: " 보고서 " } }); });
    expect(items).toHaveBeenLastCalledWith("보고서");
    await press("Delete “ls 보고서”");
    expect(forget).toHaveBeenCalledWith(7);
    expect(screen.queryByRole("button", { name: "Delete all" })).toBeNull();
    await settle(async () => { fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } }); });
    await press("Delete all");
    expect(clear).toHaveBeenCalled();
  });
});

describe("memories that wait", () => {
  const review = (change = {}) => ({ id: "m/1", tier: "semantic", text: "회의: 화요일", replaces: null, reason: "screen_repeated", staged_ms: 1, ...change });

  it("shows nothing to people who may not decide", async () => {
    const list = vi.spyOn(memoryReviewsApi, "list").mockResolvedValue(fail("no", { reviews: [] }, 403));
    renderPage(<MemoryReviews />, { language: "en" });
    await vi.waitFor(() => expect(list).toHaveBeenCalled());
    expect(screen.queryByTestId("memory-reviews")).toBeNull();
  });

  it("remembers or rejects only what a person chose", async () => {
    vi.spyOn(memoryReviewsApi, "list").mockResolvedValue(ok({ reviews: [review(), review({ id: "m2", text: "표", replaces: "글", reason: "contradiction" })] }));
    const decide = vi.spyOn(memoryReviewsApi, "decide").mockResolvedValue(ok({ reviews: [] }));
    renderPage(<MemoryReviews />, { language: "en" });
    const [first, second] = (await screen.findAllByRole("listitem")) as [HTMLElement, HTMLElement];
    expect(within(first).getByText(/on the screen several times/)).toBeTruthy();
    expect(within(second).getByText("Replaces this memory: 글")).toBeTruthy();
    expect(within(second).getByText(/already remembered/)).toBeTruthy();
    await press("Remember “회의: 화요일”");
    expect(decide).toHaveBeenLastCalledWith("m/1", "approve");
    decide.mockResolvedValueOnce(fail("", { reviews: [] }));
    await press("Reject “표”");
    expect(decide).toHaveBeenLastCalledWith("m2", "reject");
    expect(await screen.findByRole("alert")).toBeTruthy();
  });

  it("looks for proposals when asked", async () => {
    vi.spyOn(memoryReviewsApi, "list").mockResolvedValue(ok({}));
    const consolidate = vi.spyOn(memoryReviewsApi, "consolidate").mockResolvedValue(ok({ reviews: [] }));
    renderPage(<MemoryReviews />, { language: "ko" });
    expect(await screen.findByText("기다리는 제안이 없습니다.")).toBeTruthy();
    await press("지금 찾아보기");
    expect(consolidate).toHaveBeenCalled();
  });
});

describe("the routes", () => {
  it("uses the paths of the application", async () => {
    vi.restoreAllMocks();
    const calls = ["get", "post", "put", "del"].map((name) => vi.spyOn(base, name as "get").mockResolvedValue(ok({})));
    await Promise.all([
      observationApi.overview(), observationApi.change({ screen: true }), observationApi.items("a"), observationApi.clear(), observationApi.forget(3),
      memoryReviewsApi.list(), memoryReviewsApi.consolidate(), memoryReviewsApi.decide("m/1", "reject"),
    ]);
    expect(calls.map((call) => call.mock.calls.map(([path]) => path))).toEqual([
      ["/api/observation", "/api/observation/items", "/api/memory-reviews"],
      ["/api/memory-reviews/consolidate", "/api/memory-reviews/m%2F1/reject"],
      ["/api/observation/settings"],
      ["/api/observation/items", "/api/observation/items/3"],
    ]);
  });
});
