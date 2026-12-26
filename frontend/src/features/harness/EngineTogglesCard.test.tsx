import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ActionableError } from "@/api/actionable";
import { latticeApi } from "@/api/client";
import { useActionableErrorStore } from "@/store/actionableErrorStore";
import { useAppStore } from "@/store/appStore";
import {
  EngineCommandError,
  EngineTogglesCard,
  engineCommandActionable,
  formatMemoryBytes,
  toEngineActionable,
} from "./EngineTogglesCard";

function mockOneEngine() {
  return vi.spyOn(latticeApi, "harnessEngines").mockResolvedValue({
    ok: true,
    status: 200,
    source: "live",
    data: {
      resident_bytes: 0,
      engines: [
        {
          engine: "ort",
          hosting: "embedded",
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
}

function renderCard() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <EngineTogglesCard />
    </QueryClientProvider>,
  );
}

describe("EngineTogglesCard", () => {
  beforeEach(() => {
    useAppStore.setState({ language: "en" });
    useActionableErrorStore.getState().clear();
    vi.restoreAllMocks();
  });

  it("surfaces a server actionable error with a retry that re-sends the same toggle", async () => {
    mockOneEngine();
    const actionable: ActionableError = {
      code: "insufficient_memory",
      action: "free_memory",
      message: "There is not enough free memory to load this model right now.",
      remediation_steps: [],
      recommended_models: [],
      retryable: true,
      action_target: null,
      detail: "budget exceeded",
    };
    const commandSpy = vi.spyOn(latticeApi, "harnessEngineCommand").mockResolvedValue({
      ok: false,
      status: 503,
      source: "unavailable",
      data: null,
      error: "budget exceeded",
      actionable,
    });
    renderCard();
    fireEvent.click(await screen.findByTestId("harness-engine-toggle-ort"));
    await waitFor(() => expect(useActionableErrorStore.getState().error).toEqual(actionable));
    expect(commandSpy).toHaveBeenCalledWith("ort", "on");
    const retry = useActionableErrorStore.getState().retry;
    expect(retry).toBeTypeOf("function");
    await retry?.();
    await waitFor(() => expect(commandSpy).toHaveBeenCalledTimes(2));
    expect(commandSpy).toHaveBeenLastCalledWith("ort", "on");
  });

  it("builds a retryable internal error for 5xx responses without an actionable body", async () => {
    mockOneEngine();
    vi.spyOn(latticeApi, "harnessEngineCommand").mockResolvedValue({
      ok: false,
      status: 500,
      source: "unavailable",
      data: null,
      error: "Request failed (500)",
    });
    renderCard();
    fireEvent.click(await screen.findByTestId("harness-engine-toggle-ort"));
    await waitFor(() => expect(useActionableErrorStore.getState().error?.code).toBe("internal"));
    const shown = useActionableErrorStore.getState().error;
    expect(shown?.action).toBe("retry");
    expect(shown?.retryable).toBe(true);
    expect(shown?.detail).toBe("Request failed (500)");
  });

  it("reports a network rejection as an offline backend", async () => {
    mockOneEngine();
    vi.spyOn(latticeApi, "harnessEngineCommand").mockRejectedValue(new Error("Failed to fetch"));
    renderCard();
    fireEvent.click(await screen.findByTestId("harness-engine-toggle-ort"));
    await waitFor(() =>
      expect(useActionableErrorStore.getState().error?.code).toBe("backend_offline"),
    );
    expect(useActionableErrorStore.getState().error?.action).toBe("reconnect_backend");
    expect(useActionableErrorStore.getState().error?.message).toBe("Failed to fetch");
  });

  it("normalizes every failure shape into an actionable error", () => {
    const offline = engineCommandActionable(0);
    expect(offline.code).toBe("backend_offline");
    expect(offline.message).toBe("");
    expect(offline.detail).toBeUndefined();
    const wrapped = new EngineCommandError(offline);
    expect(wrapped.name).toBe("EngineCommandError");
    expect(wrapped.message).toBe("");
    expect(toEngineActionable(wrapped)).toBe(offline);
    const detailed = new EngineCommandError(engineCommandActionable(502, "bad gateway"));
    expect(detailed.message).toBe("bad gateway");
    expect(toEngineActionable("plain failure").message).toBe("plain failure");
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

  it("says it is loading, then that the engines cannot be reached, when asked to", async () => {
    let release = (_: unknown) => {};
    vi.spyOn(latticeApi, "harnessEngines").mockReturnValue(new Promise((resolve) => { release = resolve; }) as never);
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <EngineTogglesCard showUnavailable />
      </QueryClientProvider>,
    );
    expect(document.body.textContent).not.toMatch(/가져올 수 없어요|not available right now/);
    release({ ok: false, status: 503, data: null, source: "unavailable" });
    expect(await screen.findByText(/가져올 수 없어요|not available right now/)).toBeTruthy();
  });
});
