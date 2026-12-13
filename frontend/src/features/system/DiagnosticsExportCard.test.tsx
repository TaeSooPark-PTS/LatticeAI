import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { latticeApi } from "@/api/client";
import { t } from "@/i18n";
import { renderPage } from "@/test/renderPage";
import { DiagnosticsExportCard } from "./DiagnosticsExportCard";

const button = () => screen.getByRole("button", { name: t("en", "system.diagnostics.export") });

async function exportWith(response: unknown) {
  renderPage(<DiagnosticsExportCard />, { language: "en", api: { exportDiagnostics: response } });
  await userEvent.click(button());
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("DiagnosticsExportCard", () => {
  it("downloads the bundle and says how many log lines it carries", async () => {
    await exportWith({ ok: true, lines: 42 });

    expect(await screen.findByRole("status")).toHaveTextContent(t("en", "system.diagnostics.done", { lines: 42 }));
    expect(latticeApi.exportDiagnostics).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("prevents duplicate downloads while the export is pending", async () => {
    let finish!: (value: unknown) => void;
    const pending = new Promise((resolve) => { finish = resolve; });
    await exportWith(pending);
    expect(await screen.findByRole("button", { name: t("en", "system.diagnostics.exporting") })).toBeDisabled();
    finish({ ok: true, lines: 0 });
    expect(await screen.findByRole("status")).toBeVisible();
    expect(button()).toBeEnabled();
  });

  it("shows the failure reason", async () => {
    await exportWith({ ok: false, lines: 0, error: "Sign in to continue." });

    expect(await screen.findByRole("alert")).toHaveTextContent("Sign in to continue.");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("speaks Korean when the shell does", async () => {
    renderPage(<DiagnosticsExportCard />, { language: "ko", api: { exportDiagnostics: { ok: true, lines: 1 } } });

    expect(screen.getByRole("button", { name: t("ko", "system.diagnostics.export") })).toBeEnabled();
  });
});
