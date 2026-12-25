import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as api from "@/api/packs";
import type { InputSlot, Pack, PackRun } from "@/api/packs";
import { fail, ok, renderPage } from "@/test/renderPage";
import { sendTo } from "./files";
import { PackRunner } from "./PackRunner";

const arrow = "application/vnd.apache.arrow.file";
const slots: InputSlot[] = [{ slot: "tables", media_types: [arrow], required: true, many: true }, { slot: "note", media_types: ["text/plain"] }];
const pack = {
  manifest: {
    id: "data-duckdb", capabilities: {},
    actions: [{ name: "query", title: { en: "Query", ko: "질의" }, description: { en: "Asks.", ko: "묻습니다." }, input: { type: "object", properties: {} }, inputs: slots }],
  },
} as unknown as Pack;
const made = (name: string, media_type: string) => ({ name, media_type, size: 1, sha256: "" });
const run = (change: Partial<PackRun>): PackRun => ({ id: "run1", pack: "data-duckdb", action: "query", permille: 0, message: "", status: "done", ...change });
const about = { locale: "ko", utc_offset_minutes: 540 };
const sales = () => new File(["이름,값"], "매출.csv", { type: "text/csv" });

beforeEach(() => vi.spyOn(api, "listPackRuns").mockResolvedValue(ok({ runs: [
  { id: "r1", pack: "data-parquet", action: "convert", started_at_ms: 2, running: false, files: [made("주문.arrow", arrow), made("요약.txt", "text/plain")] },
  { id: "r2", pack: "data-parquet", action: "convert", started_at_ms: 1, running: false, files: [made("반품.arrow", arrow), made("메모.txt", "text/plain")] },
] }) as never));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("uses results of earlier runs in place of files", async () => {
  const start = vi.spyOn(api, "startPack").mockResolvedValue(fail("no", { run: "" }) as never);
  const send = vi.spyOn(api, "sendPackFile");
  const { container } = renderPage(<PackRunner pack={pack} />, { language: "en" });
  const go = screen.getByRole("button", { name: "Run" }) as HTMLButtonElement;
  expect(go.disabled).toBe(true);
  fireEvent.click(await screen.findByLabelText(/주문.arrow/));
  fireEvent.click(screen.getByLabelText(/반품.arrow/));
  fireEvent.click(screen.getByLabelText(/요약.txt/));
  fireEvent.click(screen.getByLabelText(/메모.txt/));
  fireEvent.change(container.querySelectorAll('input[type="file"]')[1]!, { target: { files: [new File(["x"], "x.txt")] } });
  fireEvent.click(go);
  expect(await screen.findByText("no")).toBeTruthy();
  expect(send).not.toHaveBeenCalled();
  expect(start.mock.calls[0]![1].files).toEqual([
    { slot: "tables", run: "r1", index: 0 }, { slot: "tables", run: "r2", index: 0 }, { slot: "note", run: "r2", index: 1 },
  ]);
  fireEvent.click(screen.getByLabelText(/주문.arrow/));
  expect((screen.getByLabelText(/주문.arrow/) as HTMLInputElement).checked).toBe(false);
  expect((screen.getByLabelText(/반품.arrow/) as HTMLInputElement).checked).toBe(true);
});

it("shows no results when they cannot be read or the form is gone", async () => {
  vi.mocked(api.listPackRuns).mockResolvedValueOnce(fail("busy", { runs: [] }) as never);
  renderPage(<PackRunner pack={pack} />, { language: "en" }).unmount();
  await waitFor(() => expect(api.listPackRuns).toHaveBeenCalledTimes(1));
  vi.mocked(api.listPackRuns).mockResolvedValueOnce(fail("busy", { runs: [] }) as never);
  renderPage(<PackRunner pack={pack} />, { language: "en" });
  await waitFor(() => expect(api.listPackRuns).toHaveBeenCalledTimes(2));
  expect(screen.queryByText("Use a result of an earlier run")).toBeNull();
});

it("turns a table into Arrow for a pack that reads nothing else", async () => {
  const send = vi.spyOn(api, "sendPackFile").mockResolvedValue(ok({ file: "f1", size: 1 }) as never);
  const start = vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "c1" }) as never);
  const look = vi.spyOn(api, "getPackRun")
    .mockResolvedValueOnce(ok({ run: run({ status: "running" }), questions: [] }) as never)
    .mockResolvedValueOnce(ok({ run: run({ id: "c1", result: { output: {}, files: [made("매출.arrow", arrow)], proposals: [], effects: [] } }), questions: [] }) as never);
  expect(await sendTo(slots[0]!, sales(), about)).toEqual({ file: { slot: "tables", run: "c1", index: 0 } });
  expect(send.mock.calls[0]![0].type).toBe("text/csv");
  expect(start).toHaveBeenCalledWith("data-parquet", { ...about, action: "convert", input: { format: "arrow" }, files: [{ slot: "files", file: "f1" }] });
  expect(look).toHaveBeenCalledTimes(2);

  const failed = { code: "invalid_input", message: "row 3" };
  look.mockResolvedValueOnce(ok({ run: run({ status: "failed", error: failed }), questions: [] }) as never).mockResolvedValueOnce(fail("gone", {}, 404) as never);
  expect(await sendTo(slots[0]!, sales(), about)).toEqual({ error: failed });
  expect(await sendTo(slots[0]!, sales(), about)).toEqual({ error: { code: "not_found" } });
  start.mockResolvedValueOnce(fail("switch it on first", { run: "" }) as never);
  expect(await sendTo(slots[0]!, sales(), about)).toEqual({ error: { code: "converter", message: "switch it on first" } });
  expect(await sendTo(slots[1]!, new File(["x"], "x.txt"), about)).toEqual({ file: { slot: "note", file: "f1" } });
});

it("shows pictures among the results and gives their memory back", async () => {
  const revoke = vi.fn();
  vi.stubGlobal("URL", Object.assign(URL, { revokeObjectURL: revoke }));
  const open = vi.spyOn(api, "openPackFile").mockResolvedValueOnce({ url: "blob:a" }).mockResolvedValueOnce({ error: "gone" });
  vi.spyOn(api, "startPack").mockResolvedValue(ok({ run: "run1" }) as never);
  const files = [made("도면.svg", "image/svg+xml"), made("표.csv", "text/csv"), made("사진.png", "image/png")];
  vi.spyOn(api, "getPackRun").mockResolvedValue(ok({ run: run({ result: { output: null, files, proposals: [], effects: [] } }), questions: [] }) as never);
  const page = renderPage(<PackRunner pack={pack} />, { language: "en" });
  fireEvent.click(await screen.findByLabelText(/주문.arrow/));
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  expect(((await screen.findByAltText("도면.svg")) as HTMLImageElement).src).toBe("blob:a");
  expect(open.mock.calls).toEqual([["run1", 0], ["run1", 2]]);
  expect(screen.queryByAltText("사진.png")).toBeNull();
  page.unmount();
  expect(revoke).toHaveBeenCalledWith("blob:a");

  let late: (file: { url: string }) => void = () => undefined;
  open.mockReset().mockImplementation(() => new Promise((done) => { late = done; }));
  const again = renderPage(<PackRunner pack={pack} />, { language: "en" });
  fireEvent.click(await screen.findByLabelText(/주문.arrow/));
  fireEvent.click(screen.getByRole("button", { name: "Run" }));
  await waitFor(() => expect(open).toHaveBeenCalled());
  again.unmount();
  late({ url: "blob:late" });
  await waitFor(() => expect(revoke).toHaveBeenCalledWith("blob:late"));
});
