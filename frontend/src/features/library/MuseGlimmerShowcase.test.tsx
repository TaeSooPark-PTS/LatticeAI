import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { jsonResponse, recordFetch, resetDispatcher, setResponder } from "@/test/apiClientHarness";
import { ok, renderPage } from "@/test/renderPage";
import { latticeApi } from "@/api/client";
import { museId } from "@/api/modelsFit";
import { ModelsPanel } from "./ModelsPanel";
import { MuseGlimmerShowcase } from "./MuseGlimmerShowcase";

afterEach(() => {
  resetDispatcher();
  vi.restoreAllMocks();
});

const fit = {
  plan: { context_tokens: 32768 },
  memory: { weights_bytes: 2 ** 34, kv_bytes: 2 ** 31, drafter_bytes: 0, headroom_bytes: 2 ** 33 },
  speculative: { engine_supports_dflash2: true, drafter_available: true },
  multimodal: { status: "engine_upgrade_required" },
};

it("keeps fit, drafter and projector independent while rechecking", async () => {
  recordFetch(() => jsonResponse(fit));
  const props = { language: "en", onPrepare: vi.fn() } as const;
  const view = render(<MuseGlimmerShowcase {...props} />);
  await screen.findByText("Fits");
  expect(screen.getByText("16.00 GiB")).toBeTruthy();
  expect(screen.getByText("DFlash-2 · Ready")).toBeTruthy();
  expect(screen.getByText("Multimodal · Engine upgrade required")).toBeTruthy();
  fireEvent.click(screen.getByText("Load Muse"));
  expect(props.onPrepare).toHaveBeenCalledOnce();
  const recheck = () => fireEvent.click(screen.getByText("Recheck device fit"));
  setResponder(() => jsonResponse({ ...fit, plan: { context_tokens: 8192 }, speculative: { engine_supports_dflash2: false } }));
  recheck();
  await screen.findByText("Limited context");
  expect(screen.getByText("DFlash-2 · Unsupported")).toBeTruthy();
  setResponder(() => jsonResponse({ ...fit, speculative: { engine_supports_dflash2: true, drafter_available: false } }));
  recheck();
  await screen.findByText("DFlash-2 · Missing");
  setResponder(() => jsonResponse({ code: "model_too_large", action: "free_memory" }, 422));
  recheck();
  await screen.findByText("Insufficient memory");
  view.rerender(<MuseGlimmerShowcase {...props} active />);
  expect(screen.getByText("Active")).toBeDisabled();
});

it("ignores a check that ends after it closed", async () => {
  let answer: (response: Response) => void = () => undefined;
  recordFetch(() => jsonResponse(fit));
  setResponder(() => new Promise((resolve) => { answer = resolve; }));
  const errors = vi.spyOn(console, "error");
  const { unmount } = render(<MuseGlimmerShowcase language="en" />);
  await waitFor(() => expect(answer).toHaveLength(1));
  unmount();
  answer(jsonResponse(fit));
  await new Promise((done) => setTimeout(done, 5));
  expect(errors).not.toHaveBeenCalled();
});

it("uses the library consent and streaming preparation path", async () => {
  recordFetch(() => jsonResponse({}, 404));
  renderPage(<ModelsPanel />, { language: "en", api: { streamModelPrepare: ok({}) } });
  const install = screen.getByText("Install and load Muse");
  expect(install).toBeDisabled();
  fireEvent.click(screen.getAllByRole("checkbox")[0]!);
  fireEvent.click(install);
  await waitFor(() => expect(latticeApi.streamModelPrepare).toHaveBeenCalledWith(
    { model: museId, engine: "llamacpp", allow_download: true }, expect.anything(),
  ));
});

it("shows a planned context without misrepresenting the drafter as active", async () => {
  const { ActiveModelIndicator } = await import("../brain/ActiveModelIndicator");
  recordFetch(() => jsonResponse(fit));
  render(<ActiveModelIndicator language="en" modelName="Muse" runtime={{ current: museId }} />);
  await screen.findByText("Planned context · 32768 tokens");
  expect(screen.getByText("DFlash-2 · Ready")).toBeTruthy();
});

it("opens the existing onboarding consent step for a supported Muse recommendation", async () => {
  const { RecommendationScreen } = await import("@/components/onboarding/RecommendationScreen");
  const select = vi.fn();
  const model = {
    id: museId, loadId: museId, engine: "llamacpp", name: "Muse", shortName: "Muse",
    family: "Muse", size: "16 GB", role: "advanced" as const, reason: "test", supported: true,
    downloadRequired: true, downloadSize: "16 GB", storageLocation: "models", externalHost: "",
    estimatedDownloadMinutes: 10, estimatedFirstResponseSeconds: 2, parameterBillions: 30,
  };
  renderPage(<RecommendationScreen status="ready" reason={null} recommendations={[model]} analysis={null}
    onSelect={select} onRetry={vi.fn()} onBack={vi.fn()} onSkipModel={vi.fn()} />, { language: "en" });
  fireEvent.click(screen.getByText("Review Muse setup"));
  expect(select).toHaveBeenCalledWith(model);
});
