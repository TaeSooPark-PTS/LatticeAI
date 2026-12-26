import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as base from "@/api/base";
import { idle, screenApi, type KeptMacro, type ScreenAnswer, type ScreenView } from "@/api/screen";
import * as page from "@/test/renderPage";
import { ScreenLight } from "./ScreenLight";
import { ScreenMacros } from "./ScreenMacros";
import { ScreenQuestions } from "./ScreenQuestions";

const { renderPage } = page;
const ok = (data: unknown) => page.ok(data) as never;
const refuse = (code?: string, status = 409) => ({ ...page.fail("English detail", {}, status), code }) as never;
const settle = (work: () => void) => act(async () => { work(); await new Promise((done) => setTimeout(done, 5)); });
const press = (name: string | RegExp) => settle(() => { fireEvent.click(screen.getByRole("button", { name })); });
const write = (name: string | RegExp, value: string) => fireEvent.change(screen.getByLabelText(name), { target: { value } });
const waiting = () => new Promise<never>(() => {});

const REPORT: KeptMacro = {
  id: "m1", made_ms: 1, ran_ms: null, finished: null,
  macro: {
    name: "주간 보고", parameters: ["제목"],
    steps: [
      { target: { app: "Mail", role: "AXTextField", label: "Subject" }, act: { kind: "write", text: "{{제목}}" } },
      { target: { app: "Mail", role: "AXTextField", label: "Body" }, act: { kind: "keys", chord: ["cmd", "a"] } },
      { target: { app: "Mail", role: "AXScrollArea", label: "List" }, act: { kind: "scroll", dx: 0, dy: 3 } },
      { target: { app: "Mail", role: "AXButton", label: "Save" }, act: { kind: "press" } },
    ],
  },
};

let tell: (seen: Partial<ScreenView>) => Promise<void>;
let send: (seen: Partial<ScreenView>) => void;
let view: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  let hand: ((result: never) => void) | null = null;
  let seq = 0;
  view = vi.spyOn(screenApi, "view").mockImplementation(() => new Promise((resolve) => { hand = resolve as never; }));
  send = (seen) => hand?.(ok({ ...idle, ...seen, seq: (seq += 1) }));
  tell = (seen) => act(async () => {
    const asked = view.mock.calls.length;
    send(seen);
    await vi.waitFor(() => expect(view.mock.calls.length).toBeGreaterThan(asked));
    await new Promise((done) => setTimeout(done, 5));
  });
});
afterEach(() => vi.restoreAllMocks());

describe("the light at the top", () => {
  it("shows nothing while nothing happens and asks for the next state at once", async () => {
    renderPage(<ScreenLight language="ko" />);
    await tell({});
    expect(screen.queryByRole("group")).toBeNull();
    expect(view.mock.calls.map(([after]: unknown[]) => after)).toEqual([undefined, 1]);
  });

  it("names everything that happens, stops all of it and lets it go on", async () => {
    const stop = vi.spyOn(screenApi, "stop").mockResolvedValue(ok({ ...idle, stopped: "by hand" }));
    const goOn = vi.spyOn(screenApi, "goOn").mockResolvedValueOnce(refuse(undefined, 403)).mockResolvedValue(ok(idle));
    renderPage(<ScreenLight language="ko" />);
    await tell({ capture: true, control: true, microphone: true, recording: 2, watching: true });
    expect(screen.getByRole("status").textContent).toBe("화면 조작 중 · 화면 읽는 중 · 마이크 듣는 중 · 작업 기록 중 · 2단계");
    await press("모두 멈추기");
    expect(stop).toHaveBeenCalledOnce();
    expect(screen.getByRole("status").textContent).toBe("화면 작업 멈춤");
    await press("다시 허용");
    expect(screen.getByRole("alert").textContent).toContain("관리자만");
    await press("다시 허용");
    expect(goOn).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("group")).toBeNull();
  });

  it("keeps showing that screens are remembered", async () => {
    renderPage(<ScreenLight language="en" />);
    await tell({ watching: true });
    expect(screen.getByRole("status").textContent).toBe("Remember for a day is on");
  });

  it("keeps the last state while it may not look, and forgets it when the service breaks", async () => {
    vi.useFakeTimers();
    try {
      view.mockReset().mockResolvedValueOnce(ok({ ...idle, watching: true })).mockResolvedValueOnce(refuse(undefined, 403)).mockResolvedValueOnce(refuse(undefined, 500)).mockImplementation(waiting);
      renderPage(<ScreenLight language="en" />);
      await act(() => vi.advanceTimersByTimeAsync(5_005));
      expect(view).toHaveBeenCalledTimes(2);
      expect(screen.getByRole("group")).toBeTruthy();
      await act(() => vi.advanceTimersByTimeAsync(5_005));
      expect(screen.queryByRole("group")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("ignores a state that arrives after it closed", async () => {
    const { client, unmount } = renderPage(<ScreenLight language="en" />);
    const kept = vi.spyOn(client, "setQueryData");
    unmount();
    await settle(() => send({ watching: true }));
    expect(kept).not.toHaveBeenCalled();
    expect(view).toHaveBeenCalledTimes(1);
  });

  it("looks again after the service was away and asks no more once it is gone", async () => {
    vi.useFakeTimers();
    try {
      view.mockReset().mockResolvedValueOnce(ok({ ...idle, watching: true })).mockResolvedValueOnce(page.fail("down", idle, 0) as never).mockImplementation(waiting);
      const { unmount } = renderPage(<ScreenLight language="en" />);
      await act(() => vi.advanceTimersByTimeAsync(5));
      expect(screen.getByRole("group")).toBeTruthy();
      await act(() => vi.advanceTimersByTimeAsync(5_005));
      expect(screen.queryByRole("group")).toBeNull();
      await act(() => vi.advanceTimersByTimeAsync(5_005));
      expect(view).toHaveBeenCalledTimes(3);
      const signal = view.mock.calls[2]![1] as AbortSignal;
      unmount();
      expect(signal.aborted).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("screen tasks that run again", () => {
  it("shows the steps, needs every value, runs with it and tells how far it came", async () => {
    vi.spyOn(screenApi, "macros").mockResolvedValue(ok({ macros: [REPORT, { ...REPORT, id: "m2", finished: false, macro: { ...REPORT.macro, name: "둘째", parameters: [] } }] }));
    const run = vi.spyOn(screenApi, "run")
      .mockResolvedValueOnce(ok({ finished: false, steps: [{}], stopped: "no such element", looks: 1 }))
      .mockResolvedValueOnce(ok({ finished: true, steps: [{}, {}, {}, {}], stopped: null, looks: 2 }))
      .mockResolvedValueOnce(refuse("other"))
      .mockImplementationOnce(waiting);
    renderPage(<ScreenMacros language="ko" />);
    const start = (await screen.findByRole("button", { name: "주간 보고 실행" })) as HTMLButtonElement;
    expect(document.body.textContent).toContain("Subject에 \"{{제목}}\" 쓰기");
    expect(document.body.textContent).toContain("Body에서 cmd+a 누르기");
    expect(document.body.textContent).toContain("Save 누르기");
    expect(screen.getByText("지난번에 멈춤")).toBeTruthy();
    expect(start.disabled).toBe(true);
    write("제목", "52주");
    await press("주간 보고 실행");
    expect(run).toHaveBeenCalledWith("m1", { 제목: "52주" });
    expect(screen.getByRole("alert").textContent).toBe("1/4단계에서 멈췄습니다. no such element");
    await press("주간 보고 실행");
    expect(screen.getByText("4단계를 모두 마쳤습니다.")).toBeTruthy();
    await press("주간 보고 실행");
    expect(screen.getByRole("alert").textContent).toContain("앱이 앞에 오지 않았습니다");
    await press("주간 보고 실행");
    expect(screen.getByRole("status").textContent).toContain("Mail 창을 앞으로");
  });

  it("shows a task that ended well, one without steps and a stop without a reason", async () => {
    vi.spyOn(screenApi, "macros").mockResolvedValue(ok({ macros: [{ ...REPORT, finished: true, macro: { name: "Empty", steps: [] } }] }));
    vi.spyOn(screenApi, "run").mockResolvedValueOnce(ok({ finished: false, steps: [], stopped: null, looks: 0 })).mockImplementationOnce(waiting);
    renderPage(<ScreenMacros language="ko" />);
    await screen.findByText("Empty");
    expect(screen.queryByText("지난번에 멈춤")).toBeNull();
    await press("Empty 실행");
    expect(screen.getByRole("alert").textContent?.trim()).toBe("0/0단계에서 멈췄습니다.");
    await press("Empty 실행");
    expect(screen.getByRole("status").textContent).toContain("창을 앞으로");
  });

  it("deletes only after a second press", async () => {
    vi.spyOn(screenApi, "macros").mockResolvedValueOnce(ok({ macros: [REPORT] })).mockResolvedValue(ok({ macros: [] }));
    const forget = vi.spyOn(screenApi, "forget").mockResolvedValue(ok({ deleted: 1 }));
    renderPage(<ScreenMacros language="en" />);
    await screen.findByText("주간 보고");
    await press("Delete 주간 보고");
    fireEvent.blur(screen.getByRole("button", { name: "Really delete" }));
    await press("Delete 주간 보고");
    expect(forget).not.toHaveBeenCalled();
    await press("Really delete");
    expect(forget).toHaveBeenCalledWith("m1");
    expect(await screen.findByText("No task was recorded yet.")).toBeTruthy();
  });

  it("records under a name, follows the steps and keeps or discards them", async () => {
    vi.spyOn(screenApi, "macros").mockResolvedValue(ok({ macros: [] }));
    const record = vi.spyOn(screenApi, "record").mockResolvedValueOnce(refuse("busy")).mockResolvedValue(ok({}));
    const finish = vi.spyOn(screenApi, "finish").mockResolvedValue(ok({ skipped: ["moved by place"] }));
    const cancel = vi.spyOn(screenApi, "cancel").mockResolvedValue(refuse("unheard of"));
    renderPage(<><ScreenLight language="en" /><ScreenMacros language="en" /></>);
    await screen.findByText("No task was recorded yet.");
    write("Name of the task", " Weekly ");
    await press("Start recording");
    expect(record).toHaveBeenCalledWith("Weekly");
    expect(screen.getByRole("alert").textContent).toContain("under way");
    await press("Start recording");
    await tell({ recording: 0, recording_of: { name: "Weekly", steps: 0, skipped: [] } });
    expect((screen.getByRole("button", { name: "Finish recording" }) as HTMLButtonElement).disabled).toBe(true);
    await tell({ recording: 3, recording_of: { name: "Weekly", steps: 3, skipped: [] } });
    expect(screen.getByText(/Steps recorded so far: 3/)).toBeTruthy();
    await press("Discard recording");
    expect(cancel).toHaveBeenCalledOnce();
    expect(screen.getByRole("alert").textContent).toContain("could not be finished");
    await press("Finish recording");
    expect(finish).toHaveBeenCalledOnce();
    expect(screen.getByText(/cannot be found again by name: 1/)).toBeTruthy();
  });

  it("tells who may use it", async () => {
    vi.spyOn(screenApi, "macros").mockResolvedValue(refuse(undefined, 403));
    renderPage(<ScreenMacros language="en" />);
    expect((await screen.findByRole("alert")).textContent).toBe("Only an administrator can use this.");
    expect(screen.queryByRole("button")).toBeNull();
  });
});

describe("questions about the screen", () => {
  const answer: ScreenAnswer = {
    answer: "합계는 12만 원입니다 [1].", app: "Sheets", title: "예산", read: 9, left_out: 1, hidden: 2, picture: null,
    evidence: [
      { number: 1, app: "Sheets", text: "합계 120,000", place: { x: 1, y: 2, width: 3, height: 4 }, last_ms: null, pictured: false },
      { number: 4, app: "Mail", text: "예산 메일", place: null, last_ms: 1_798_000_000_000, pictured: false },
    ],
  };

  it("answers with evidence and frames it on the screen", async () => {
    const ask = vi.spyOn(screenApi, "ask").mockResolvedValue(ok(answer));
    const point = vi.spyOn(screenApi, "pointOut").mockResolvedValueOnce(refuse("gone")).mockImplementationOnce(waiting);
    renderPage(<ScreenQuestions language="ko" />);
    expect((screen.getByRole("button", { name: "묻기" }) as HTMLButtonElement).disabled).toBe(true);
    write("질문", " 합계가 얼마야? ");
    write("지난 화면", "60");
    await press("묻기");
    expect(ask).toHaveBeenCalledWith("합계가 얼마야?", true, 60);
    expect(screen.getByRole("status").textContent).toBe(answer.answer);
    for (const said of ["Sheets · 예산에서 읽은 글", "Sheets · 지금 화면", "글 1개는", "곳 2군데는"]) expect(document.body.textContent).toContain(said);
    await press("화면에서 보기: 합계 120,000");
    expect(point).toHaveBeenCalledWith("Sheets", ["합계 120,000"]);
    expect(screen.getByRole("alert").textContent).toContain("화면에 없습니다");
    await press(/화면에서 보기/);
    expect(screen.getByText(/10초 안에 Sheets 창을/)).toBeTruthy();
  });

  it("tells what came from the picture and why there was none", async () => {
    const line = { number: 1, app: "Charts", text: "March is the highest", place: null, last_ms: null, pictured: true };
    vi.spyOn(screenApi, "ask")
      .mockResolvedValueOnce(ok({ ...answer, picture: "read", evidence: [line] }))
      .mockResolvedValueOnce(ok({ ...answer, picture: "missing" }))
      .mockResolvedValueOnce(ok({ ...answer, picture: "busy" }))
      .mockResolvedValueOnce(refuse("picture", 409));
    renderPage(<ScreenQuestions language="en" />);
    write("Question", "Which month?");
    for (const said of ["read from the picture, can be wrong", "small model that reads pictures", "Only the text was used", "or more memory is free"]) {
      await press("Ask");
      expect(document.body.textContent).toContain(said);
    }
  });

  it("shows only what an answer has", async () => {
    vi.spyOn(screenApi, "ask").mockResolvedValueOnce(ok({ ...answer, app: null, evidence: [], left_out: 0, hidden: 0 })).mockImplementation(waiting);
    renderPage(<ScreenQuestions language="en" />);
    write("Question", "What is open?");
    await press("Ask");
    const said = screen.getByRole("status");
    expect(said.parentElement?.children).toHaveLength(1);
    await press("Ask");
    expect(screen.getByRole("status").textContent).not.toBe(answer.answer);
  });

  it("says that nothing was noticed yet, and gives one time to a short look", async () => {
    const item = { app: "Mail", text: "short", source: "screen", first_ms: 1_798_000_000_000, last_ms: 1_798_000_001_000 };
    vi.spyOn(screenApi, "timeline").mockResolvedValueOnce(ok({ items: [], noticing: true })).mockResolvedValueOnce(ok({ items: [item], noticing: true }));
    renderPage(<ScreenQuestions language="en" />);
    await press("Show earlier screens");
    expect((await screen.findByRole("status")).textContent).not.toContain("is off");
    write("Earlier screens", "10");
    await screen.findByText("short");
    expect(screen.getByRole("list").textContent).not.toContain("~");
  });

  it("says what to do while it waits and why there is no answer", async () => {
    const ask = vi.spyOn(screenApi, "ask").mockResolvedValueOnce(refuse("model", 503)).mockImplementation(waiting);
    renderPage(<ScreenQuestions language="en" />);
    write("Question", "What is open?");
    await press("Ask");
    expect(screen.getByRole("alert").textContent).toContain("No model can answer");
    fireEvent.click(screen.getByLabelText("Read the window in front"));
    expect((screen.getByRole("button", { name: "Ask" }) as HTMLButtonElement).disabled).toBe(true);
    write("Earlier screens", "10");
    await press("Ask");
    expect(ask).toHaveBeenLastCalledWith("What is open?", false, 10);
    expect(screen.getByRole("status").textContent).toContain("earlier screens");
  });

  it("shows earlier screens only when asked", async () => {
    const item = { app: "Mail", text: "예산 메일", source: "screen", first_ms: 1_798_000_000_000, last_ms: 1_798_000_600_000 };
    const line = vi.spyOn(screenApi, "timeline").mockResolvedValueOnce(ok({ items: [item], noticing: true })).mockResolvedValueOnce(ok({ items: [], noticing: false })).mockResolvedValueOnce(refuse(undefined, 403));
    renderPage(<ScreenQuestions language="en" />);
    expect(line).not.toHaveBeenCalled();
    await press("Show earlier screens");
    expect(await screen.findByText("예산 메일")).toBeTruthy();
    expect(line).toHaveBeenCalledWith(1440);
    write("Earlier screens", "10");
    expect(await screen.findByText(/Remember for a day is off/)).toBeTruthy();
    write("Earlier screens", "60");
    expect((await screen.findByRole("alert")).textContent).toContain("administrator");
    await press("Hide earlier screens");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

it("sends each request where the service expects it", async () => {
  const sent: string[] = [];
  for (const way of ["get", "post", "del"] as const) {
    vi.spyOn(base, way).mockImplementation(((path: string, body: unknown) => {
      sent.push(way === "post" ? `${way} ${path} ${JSON.stringify(body)}` : `${way} ${path}`);
      return Promise.resolve(ok({}));
    }) as never);
  }
  const json = vi.spyOn(base, "apiJson").mockResolvedValue(ok({}));
  view.mockRestore();
  await Promise.all([
    screenApi.view(), screenApi.view(3), screenApi.stop(), screenApi.goOn(), screenApi.macros(), screenApi.forget("a/b"), screenApi.run("a/b", { x: "1" }),
    screenApi.record("n"), screenApi.cancel(), screenApi.finish(), screenApi.timeline(10), screenApi.ask("q", true, 0), screenApi.pointOut("Mail", ["t"]),
  ]);
  expect(json.mock.calls.map(([way, path, { query }]) => [way, path, query])).toEqual([
    ["GET", "/api/screen/state", {}],
    ["GET", "/api/screen/state", { after: 3, wait_ms: 20_000 }],
  ]);
  expect(sent).toEqual([
    "post /api/screen/stop {}",
    "post /api/screen/resume {}",
    "get /api/screen/macros",
    "del /api/screen/macros/a%2Fb",
    'post /api/screen/macros/a%2Fb/run {"parameters":{"x":"1"},"wait_ms":10000}',
    'post /api/screen/recording {"name":"n"}',
    "del /api/screen/recording",
    "post /api/screen/recording/finish {}",
    "get /api/screen/timeline",
    'post /api/screen/ask {"question":"q","look":true,"minutes":0,"wait_ms":10000}',
    'post /api/screen/point-out {"app":"Mail","texts":["t"],"wait_ms":10000}',
  ]);
});
