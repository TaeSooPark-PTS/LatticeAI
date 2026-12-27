import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import "@/i18n/workspace";

import { latticeApi } from "@/api/client";
import { WhatIfPanel } from "./WhatIfPanel";

function renderPanel(language: "ko" | "en" = "en") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <WhatIfPanel language={language} />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("WhatIfPanel", () => {
  it("computes breakpoints, handles withheld mismatches, saves and loads scenarios", async () => {
    vi.spyOn(latticeApi, "listWhatIfScenarios").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        workspace_id: "personal",
        scenarios: [{ scenario_id: "sc-1", title: "GPU Quote" }],
      },
    } as never);

    const computeSpy = vi.spyOn(latticeApi, "computeWhatIf")
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: {
          withheld: false,
          breakpoints: [{ left: "Plan A", right: "Plan B", quantity: "100", exact: true }],
          rankings: [{ quantity: "100", lines: [{ model_id: "Plan A", receipt: { label: "Plan A", formula: "100000 + 1000 * 100" }, total: "200000" }] }],
        },
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { withheld: false, breakpoints: [], rankings: [] },
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { withheld: true, message: "currency mismatch" },
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { withheld: true },
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 400,
        source: "live",
        error: "invalid decimal",
        data: {},
      } as never)
      .mockResolvedValueOnce({
        ok: false,
        status: 500,
        source: "unavailable",
        data: {},
      } as never);

    const saveSpy = vi.spyOn(latticeApi, "saveWhatIfScenario")
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: { scenario_id: "sc-0" } } as never)
      .mockResolvedValueOnce({ ok: true, status: 200, source: "live", data: { scenario_id: "sc-2" } } as never)
      .mockResolvedValueOnce({ ok: false, status: 400, source: "live", error: "bad model", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 503, source: "unavailable", data: {} } as never);

    const loadSpy = vi.spyOn(latticeApi, "loadWhatIfScenario")
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: {
          scenario: {
            title: "GPU Quote",
            assumptions: [{ name: "quantity", value: "100" }],
            models: [
              { id: "m1", label: "A100", fixed: "50000", per_unit: "500", currency: "USD", unit: "hr" },
              { id: "", label: "", fixed: undefined, per_unit: undefined, currency: "", unit: "" },
            ],
          },
          result: { withheld: false, breakpoints: [], rankings: [] },
        },
      } as never)
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        source: "live",
        data: { scenario: { models: [] } },
      } as never)
      .mockResolvedValueOnce({ ok: false, status: 404, source: "live", error: "not found", data: {} } as never)
      .mockResolvedValueOnce({ ok: false, status: 500, source: "unavailable", data: {} } as never);

    renderPanel("en");
    expect(await screen.findByTestId("whatif-saved-list")).toBeTruthy();

    await userEvent.click(screen.getByTestId("whatif-add-option"));
    const labels = screen.getAllByLabelText("Option label");
    fireEvent.change(labels[2]!, { target: { value: "Plan C" } });
    fireEvent.change(screen.getAllByLabelText("Fixed cost")[2]!, { target: { value: "10000" } });
    fireEvent.change(screen.getAllByLabelText("Per-unit cost")[2]!, { target: { value: "1500" } });
    fireEvent.change(screen.getAllByLabelText("Currency")[2]!, { target: { value: "USD" } });
    fireEvent.change(screen.getAllByLabelText("Unit")[2]!, { target: { value: "hr" } });
    await userEvent.click(screen.getAllByRole("button", { name: "Remove" })[2]!);

    fireEvent.change(screen.getAllByLabelText("Option label")[0]!, { target: { value: "" } });
    fireEvent.change(screen.getAllByLabelText("Fixed cost")[0]!, { target: { value: "" } });
    fireEvent.change(screen.getAllByLabelText("Per-unit cost")[0]!, { target: { value: "" } });
    fireEvent.change(screen.getAllByLabelText("Currency")[0]!, { target: { value: "" } });
    fireEvent.change(screen.getAllByLabelText("Unit")[0]!, { target: { value: "" } });
    await userEvent.click(screen.getByTestId("whatif-add-option"));
    await userEvent.click(screen.getAllByRole("button", { name: "Remove" })[2]!);
    await userEvent.click(screen.getByTestId("whatif-save"));

    fireEvent.change(screen.getAllByLabelText("Source and location")[0]!, { target: { value: "quote A, page 1" } });
    fireEvent.change(screen.getByTestId("whatif-title"), { target: { value: "Vendor A vs B" } });
    fireEvent.change(screen.getByTestId("whatif-quantities"), { target: { value: "50, 100" } });

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(screen.getByTestId("whatif-result").textContent).toContain("Plan A ↔ Plan B @ 100"));
    expect(screen.getByTestId("whatif-result").textContent).toContain("Q=100: Plan A=200000 (100000 + 1000 * 100)");
    const mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
    const fetcher = vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(new Response("", { status: 422 }))
      .mockResolvedValueOnce(new Response("wrong type")).mockResolvedValueOnce(new Response("xlsx", { headers: { "content-type": mime } }));
    const release = vi.fn();
    vi.stubGlobal("URL", class extends URL {
      static override createObjectURL = vi.fn(() => "blob:scenario");
      static override revokeObjectURL = release;
    });
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const button = screen.getByRole("button", { name: "Export XLSX with evidence" });
    await userEvent.click(button);
    await screen.findByText(/XLSX 422/);
    await userEvent.click(button);
    await screen.findByText(/XLSX 200/);
    await userEvent.click(button);
    await waitFor(() => expect(click).toHaveBeenCalledOnce());
    expect(release).toHaveBeenCalledWith("blob:scenario");
    expect(fetcher.mock.calls[2]![1]?.body).toContain("quote A, page 1");
    fetcher.mockRestore();

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(screen.getByTestId("whatif-result").textContent).toContain("No crossover breakpoint"));

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(screen.getByTestId("whatif-result").textContent).toContain("currency mismatch"));

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(screen.getByTestId("whatif-result").textContent).toContain("mismatch"));

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(screen.getByTestId("whatif-status").textContent).toContain("invalid decimal"));

    await userEvent.click(screen.getByTestId("whatif-compute"));
    await waitFor(() => expect(computeSpy).toHaveBeenCalledTimes(6));

    await userEvent.click(screen.getByTestId("whatif-save"));
    await waitFor(() => expect(screen.getByTestId("whatif-status").textContent).toContain("Scenario saved"));
    await userEvent.click(screen.getByTestId("whatif-save"));
    await waitFor(() => expect(screen.getByTestId("whatif-status").textContent).toContain("bad model"));
    await userEvent.click(screen.getByTestId("whatif-save"));
    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(4));

    await userEvent.click(screen.getByTestId("whatif-load-sc-1"));
    await waitFor(() => expect(screen.getByTestId("whatif-status").textContent).toContain("Scenario loaded"));
    await userEvent.click(screen.getByTestId("whatif-load-sc-1"));
    await userEvent.click(screen.getByTestId("whatif-load-sc-1"));
    await waitFor(() => expect(screen.getByTestId("whatif-status").textContent).toContain("not found"));
    await userEvent.click(screen.getByTestId("whatif-load-sc-1"));
    await waitFor(() => expect(loadSpy).toHaveBeenCalledTimes(4));
  });
});
