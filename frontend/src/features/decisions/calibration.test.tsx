import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { decisionsApi, type Calibration } from "@/api/decisions";
import { fail, ok, renderPage } from "@/test/renderPage";
import { CalibrationPanel, CalibrationReminder } from "./CalibrationPanel";

const FOUND: Calibration = {
  scope: "personal",
  count: 12,
  needed: 10,
  brier: "0.4100",
  reference_brier: "0.2500",
  stated: "90.0",
  happened: "50.0",
  sureness: "90.0",
  right: "50.0",
  confidence: "overconfident",
  leaning: "too_hopeful",
  curve: [
    { from: 20, to: 39, count: 2, stated: "30.0", happened: "0.0" },
    { from: 80, to: 100, count: 10, stated: "90.0", happened: "50.0" },
  ],
};

beforeEach(() => {
  vi.spyOn(decisionsApi, "calibration").mockResolvedValue(ok(FOUND) as never);
});
afterEach(() => vi.restoreAllMocks());

describe("calibration", () => {
  it("says in words what the numbers mean and lists every point of the curve", async () => {
    renderPage(<CalibrationPanel />);
    expect(await screen.findByText("자신감이 지나칩니다. 90.0% 자신했지만 50.0%만 맞았습니다.")).toBeTruthy();
    expect(screen.getByText(/바라는 쪽으로 높게 잡는 편입니다/)).toBeTruthy();
    expect(screen.getByText("브라이어 점수 0.4100")).toBeTruthy();
    expect(screen.getByRole("row", { name: "80–100% 90.0% 50.0% 10" })).toBeTruthy();
  });

  it("switches to shared decisions and waits for enough results", async () => {
    vi.mocked(decisionsApi.calibration).mockImplementation(async (scope) => ok(
      scope === "team" ? { ...FOUND, count: 2, confidence: "not_enough", leaning: "not_enough" } : { ...FOUND, count: 0, curve: [] },
    ) as never);
    renderPage(<CalibrationPanel />, { language: "en" });
    expect(await screen.findByText("No decision has a result yet.")).toBeTruthy();
    await userEvent.selectOptions(screen.getByLabelText("Whose decisions"), "team");
    expect(await screen.findByText("2 results so far. Feedback on confidence starts at 10.")).toBeTruthy();
  });

  it("says when it cannot be read", async () => {
    vi.mocked(decisionsApi.calibration).mockResolvedValue(fail("읽을 수 없습니다.", null) as never);
    renderPage(<CalibrationPanel />);
    expect((await screen.findByRole("alert")).textContent).toBe("읽을 수 없습니다.");
  });

  it("reminds of earlier judgements while a new chance is entered", async () => {
    const { rerender, container } = renderPage(<CalibrationReminder probability="85" />);
    expect(await screen.findByText("지금까지 80~100%라고 한 10번 가운데 50.0%가 그렇게 되었습니다.")).toBeTruthy();
    rerender(<></>);
    expect(container.textContent).toBe("");
  });

  it("stays silent without a chance or without experience", async () => {
    const { container } = renderPage(<><CalibrationReminder probability=" " /><CalibrationReminder probability="50" /></>);
    await vi.waitFor(() => expect(decisionsApi.calibration).toHaveBeenCalled());
    expect(container.textContent).toBe("");
  });
});
