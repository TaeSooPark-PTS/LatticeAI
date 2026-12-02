import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { latticeApi } from "@/api/client";
import { useAppStore } from "@/store/appStore";
import { EngineTogglesCard, formatMemoryBytes } from "./EngineTogglesCard";

describe("EngineTogglesCard", () => {
  beforeEach(() => {
    useAppStore.setState({ language: "en" });
    vi.restoreAllMocks();
  });

  it("formats memory bytes into MB and GB", () => {
    expect(formatMemoryBytes(0)).toBe("0 MB");
    expect(formatMemoryBytes(48 * 1024 * 1024)).toBe("48 MB");
    expect(formatMemoryBytes(2.5 * 1024 * 1024 * 1024)).toBe("2.50 GB");
  });

  it("renders per-engine memory and dispatches explicit on/off commands", async () => {
    const enginesSpy = vi.spyOn(latticeApi, "harnessEngines").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: {
        resident_bytes: 380 * 1024 * 1024,
        engines: [
          {
            engine: "ort",
            hosting: "embedded",
            state: "loaded",
            pid: null,
            memory: { bytes: 380 * 1024 * 1024, estimated: true },
            model_id: "embeddinggemma-2",
            detail: null,
            idle_shutdown: false,
            controllable: true,
          },
          {
            engine: "mlx",
            hosting: "external_process",
            state: "unloaded",
            pid: null,
            memory: null,
            model_id: null,
            detail: null,
            idle_shutdown: false,
            controllable: true,
          },
        ],
      },
    });
    const commandSpy = vi.spyOn(latticeApi, "harnessEngineCommand").mockResolvedValue({
      ok: true,
      status: 200,
      source: "live",
      data: null,
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <EngineTogglesCard />
      </QueryClientProvider>,
    );

    expect(await screen.findByTestId("harness-engines-card")).toBeTruthy();
    expect(screen.getByTestId("harness-engines-total-memory").textContent).toContain("380 MB");
    expect(screen.getByTestId("harness-engine-memory-ort").textContent).toContain("380 MB");

    fireEvent.click(screen.getByTestId("harness-engine-toggle-ort"));
    await waitFor(() => expect(commandSpy).toHaveBeenCalledWith("ort", "off"));

    fireEvent.click(screen.getByTestId("harness-engine-toggle-mlx"));
    await waitFor(() => expect(commandSpy).toHaveBeenCalledWith("mlx", "on"));
    expect(enginesSpy).toHaveBeenCalled();
  });

  it("covers empty list and all engine states including exact memory and details", async () => {
    vi.spyOn(latticeApi, "harnessEngines").mockResolvedValueOnce({
      ok: true,
      status: 200,
      source: "live",
      data: { resident_bytes: 0, engines: [] },
    });
    const emptyClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const { unmount } = render(
      <QueryClientProvider client={emptyClient}>
        <EngineTogglesCard />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("No engines registered.")).toBeTruthy();
    unmount();

    vi.spyOn(latticeApi, "harnessEngines").mockResolvedValueOnce({
      ok: true,
      status: 200,
      source: "live",
      data: {
        resident_bytes: 1024 * 1024 * 1024,
        engines: [
          {
            engine: "mlx",
            hosting: "external_process",
            state: "starting",
            pid: 123,
            memory: { bytes: 1024 * 1024 * 1024, estimated: false },
            model_id: null,
            detail: "booting",
            idle_shutdown: false,
            controllable: true,
          },
          {
            engine: "whisper",
            hosting: "embedded",
            state: "failed",
            pid: null,
            memory: null,
            model_id: null,
            detail: "bad weights",
            idle_shutdown: false,
            controllable: true,
          },
          {
            engine: "pdfium",
            hosting: "embedded",
            state: "unavailable",
            pid: null,
            memory: null,
            model_id: null,
            detail: "missing library",
            idle_shutdown: false,
            controllable: false,
          },
        ],
      },
    });
    const fullClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={fullClient}>
        <EngineTogglesCard />
      </QueryClientProvider>,
    );
    expect(await screen.findByTestId("harness-engine-row-mlx")).toBeTruthy();
    expect(screen.getByTestId("harness-engine-memory-mlx").textContent).toBe("1.00 GB");
    expect(screen.getByTestId("harness-engine-memory-whisper").textContent).toBe("0 MB");
    expect((screen.getByTestId("harness-engine-toggle-pdfium") as HTMLButtonElement).disabled).toBe(true);
  });
});
