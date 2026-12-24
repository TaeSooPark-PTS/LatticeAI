import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import * as base from "@/api/base";
import * as api from "@/api/documentParts";
import { fail, ok, renderPage } from "@/test/renderPage";
import DocumentPartsModal from "./DocumentPartsModal";
import { DocumentLibrary } from "./DocumentLibrary";
import { PartsSearch } from "./PartsSearch";

const parts = (over: Partial<api.DocumentParts>): api.DocumentParts => ({ ...api.EMPTY_PARTS, ...over });
const totals = (over: Partial<api.DocumentParts["totals"]>) => ({ ...api.EMPTY_PARTS.totals, ...over });
const formula = (over: Partial<api.Formula> = {}): api.Formula => ({
  id: "f", title: "f", latex: "E=mc^2", source: "$E=mc^2$", symbols: ["E", "m", "c"], meanings: [], notes: [], ...over,
});
const clause = (over: Partial<api.Clause> = {}): api.Clause => ({
  id: "c", title: "Leave 제3조", law: "Leave", level: "article", citation: "제3조", heading: null, text: "", citable: true, deleted: false, ...over,
});

const open = (answer: unknown, onClose = vi.fn()) => {
  vi.spyOn(api, "getDocumentParts").mockResolvedValue(answer as never);
  renderPage(<DocumentPartsModal language="en" id="d-1" name="leave.txt" onClose={onClose} />, { language: "en" });
  return onClose;
};

describe("DocumentPartsModal", () => {
  beforeEach(() => vi.restoreAllMocks());

  it("says it is loading, then that nothing was found", async () => {
    open(ok(parts({})));
    expect(screen.getByRole("status").textContent).toBeTruthy();
    expect(await screen.findByText("No formulas, clauses or sheet checks were found in this document.")).toBeTruthy();
    expect(api.getDocumentParts).toHaveBeenCalledWith("d-1");
  });

  it.each([["gone", "Could not load this. gone"], [undefined, "Could not load this."]])("shows a failure (%s)", async (reason, text) => {
    open({ ...fail("", api.EMPTY_PARTS), error: reason });
    expect((await screen.findByRole("alert")).textContent?.trim()).toBe(text);
  });

  it("lists sheet findings with place, weight and formula", async () => {
    open(ok(parts({
      sheet_audit: {
        status: "audited", formulas: 9, errors: 1, warnings: 1, infos: 1, findings_total: 5, notes_total: 2, macro_parts: ["vba"],
        findings: [
          { at: { sheet: "S", cell: "A1" }, severity: "error", kind: "circular_reference", formula: "B1" },
          { at: { sheet: "S", cell: "A2" }, severity: "warning", kind: "range_omission" },
          { at: { sheet: "S", cell: "A3" }, severity: "info", kind: "hidden_input" },
        ],
      },
    })));
    const dialog = await screen.findByRole("dialog", { name: "Structure of leave.txt" });
    expect(await within(dialog).findByText("9 formulas · 1 errors · 1 warnings · 1 hints")).toBeTruthy();
    expect(within(dialog).getByText("Refers back to itself")).toBeTruthy();
    expect(within(dialog).getByText("S!A1")).toBeTruthy();
    expect(within(dialog).getByText("=B1")).toBeTruthy();
    expect(within(dialog).getByText("Showing the first 3 of 5.")).toBeTruthy();
    expect(within(dialog).getByText("2 places could not be judged.")).toBeTruthy();
    expect(within(dialog).getByText("The file contains macros. They were not run.")).toBeTruthy();
  });

  it("shows a clean audit without a list", async () => {
    open(ok(parts({ sheet_audit: { status: "audited" } })));
    expect(await screen.findByText("0 formulas · 0 errors · 0 warnings · 0 hints")).toBeTruthy();
    expect(screen.queryByRole("list")).toBeNull();
  });

  it.each([["locked", "locked"], [undefined, "not checked"]])("never calls an unread workbook clean (%s)", async (reason, text) => {
    open(ok(parts({ sheet_audit: { status: "unread", reason } })));
    expect((await screen.findByRole("alert")).textContent).toContain(text);
  });

  it("shows changed clauses, clauses, formulas, cases, footnotes and references", async () => {
    open(ok(parts({
      revision: {
        unchanged: 4, changes_total: 2,
        changes: [
          { change: "amended", citation: "제9조", heading: "Request", before: "3 days", after: "5 days" },
          { change: "uncertain", citation: "제8조", heading: null, before: null, after: null },
        ],
      },
      clauses: [clause({ heading: "Purpose", text: "why" }), clause({ id: "c2", citation: "제4조", citable: false })],
      formulas: [
        formula({ meanings: [{ symbol: "m", meaning: "mass" }] }),
        formula({ id: "f2", latex: "", source: "[object]", notes: [{ kind: "undecoded" }] }),
      ],
      court_cases: [{ id: "k", title: "2020다1", court: "Supreme Court", decided: null }],
      footnotes: [{ id: "n", title: "[1]", text: "a note" }],
      bibliography: [{ id: "b", title: "A book" }],
      totals: totals({ clauses: 2, formulas: 2, court_cases: 1, footnotes: 1, bibliography: 1 }),
    })));
    for (const text of ["제9조", "3 days", "5 days", "Not compared", "4 clauses are unchanged", "Purpose", "why", "Number uncertain", "E=mc^2", "m: mass", "[object]", "2020다1", "A book"]) {
      expect(await screen.findByText(text, { exact: false })).toBeTruthy();
    }
    expect(screen.getByText("[1] a note")).toBeTruthy();
    expect(screen.getByText("Some symbols could not be read. The original is kept.")).toBeTruthy();
  });

  it("closes from the button and the backdrop, not from inside", async () => {
    const onClose = open(ok(parts({})));
    const dialog = screen.getByRole("dialog");
    fireEvent.mouseDown(dialog);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.mouseDown(dialog.parentElement as HTMLElement);
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("opens from the document list", async () => {
    vi.spyOn(api, "getDocumentParts").mockResolvedValue(ok(parts({})) as never);
    renderPage(<DocumentLibrary result={ok({ documents: [{ id: "d-1", filename: "leave.txt" }] }) as never} onRetry={vi.fn()} />, { language: "en" });
    await userEvent.click(screen.getByRole("button", { name: "Show the structure of leave.txt" }));
    await userEvent.click(await screen.findByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

describe("PartsSearch", () => {
  beforeEach(() => vi.restoreAllMocks());

  const ask = async (text: string) => {
    renderPage(<PartsSearch />, { language: "en" });
    if (text) await userEvent.type(screen.getByRole("textbox"), text);
    await userEvent.click(screen.getByRole("button", { name: "Find" }));
  };

  it("does nothing without words", async () => {
    const find = vi.spyOn(api, "findFormulas");
    await ask("");
    expect(find).not.toHaveBeenCalled();
  });

  it("reads a clause number with the name of its law", async () => {
    const find = vi.spyOn(api, "findClauses").mockResolvedValue(ok({ citation: "", certain: true, clauses: [clause({ text: "Ask first." })] }) as never);
    await ask("Leave rules 제3조 제1항");
    expect(await screen.findByText("Ask first.")).toBeTruthy();
    expect(find).toHaveBeenCalledWith("제3조제1항", "Leave rules");
    expect(screen.queryByText(/More than one clause/)).toBeNull();
  });

  it.each([
    [[clause(), clause({ id: "c2" })], "More than one clause fits. Check before you cite it."],
    [[], "There is no clause with that number."],
  ])("never presents an uncertain clause as certain", async (clauses, text) => {
    vi.spyOn(api, "findClauses").mockResolvedValue(ok({ citation: "", certain: false, clauses }) as never);
    await ask("제3조");
    expect(await screen.findByText(text)).toBeTruthy();
  });

  it("finds formulas and says how each one matched", async () => {
    const match = (id: string, matched: api.FormulaMatch["matched"]): api.FormulaMatch => ({
      ...formula({ id, meanings: [{ symbol: "m", meaning: "mass" }] }), source_node: "d", matched,
    });
    vi.spyOn(api, "findFormulas").mockResolvedValue(ok({
      matches: [match("1", { by: "symbol", exact: true }), match("2", { by: "symbol", exact: false }), match("3", { by: "meaning" })],
      total: 3, complete: false,
    }) as never);
    await ask("m");
    for (const text of ["Found 3 formulas.", "Same symbol", "Similar symbol", "Found by meaning", "There are many formulas, so only some were searched."]) {
      expect(await screen.findByText(text)).toBeTruthy();
    }
  });

  it("finds nothing without a warning when every formula was searched", async () => {
    vi.spyOn(api, "findFormulas").mockResolvedValue(ok({ matches: [], total: 0, complete: true }) as never);
    await ask("m");
    expect(await screen.findByText("Found 0 formulas.")).toBeTruthy();
    expect(screen.queryByText(/only some were searched/)).toBeNull();
  });

  it.each(["m", "제3조"])("shows a failure for %s", async (text) => {
    vi.spyOn(api, "findFormulas").mockResolvedValue(fail("offline", {}) as never);
    vi.spyOn(api, "findClauses").mockResolvedValue({ ...fail("", {}), error: undefined } as never);
    await ask(text);
    expect((await screen.findByRole("alert")).textContent).toContain("Could not load this.");
  });

  it("copes with a formula failure without a reason", async () => {
    vi.spyOn(api, "findFormulas").mockResolvedValue({ ...fail("", {}), error: undefined } as never);
    await ask("m");
    expect(await screen.findByRole("alert")).toBeTruthy();
  });

  it("keeps the answer to the latest question", async () => {
    let first: (value: unknown) => void = () => undefined;
    vi.spyOn(api, "findFormulas")
      .mockImplementationOnce(() => new Promise((resolve) => { first = resolve as never; }))
      .mockResolvedValueOnce(ok({ matches: [], total: 2, complete: true }) as never);
    await ask("m");
    await userEvent.click(screen.getByRole("button", { name: "Find" }));
    expect(await screen.findByText("Found 2 formulas.")).toBeTruthy();
    first(ok({ matches: [], total: 1, complete: true }));
    await Promise.resolve();
    expect(screen.queryByText("Found 1 formulas.")).toBeNull();
  });
});

describe("documentParts requests", () => {
  beforeEach(() => vi.restoreAllMocks());

  it("asks the three routes", async () => {
    const get = vi.spyOn(base, "get").mockResolvedValue(ok({}) as never);
    await api.getDocumentParts("d 1");
    await api.findFormulas("m");
    await api.findClauses("제3조", "법");
    expect(get.mock.calls.map(([path, , query]) => [path, query])).toEqual([
      ["/knowledge-graph/document-parts", { document_id: "d 1" }],
      ["/knowledge-graph/formulas", { q: "m" }],
      ["/knowledge-graph/clauses", { citation: "제3조", law: "법" }],
    ]);
  });
});
