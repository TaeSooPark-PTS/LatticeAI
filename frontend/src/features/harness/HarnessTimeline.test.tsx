import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";
import { HarnessTimeline } from "./HarnessTimeline";

it("shows an empty state, then one row per record with its detail", () => {
  const { rerender } = render(<HarnessTimeline records={[]} language="en" />);
  expect(screen.getByRole("status").textContent).toBe("No steps yet.");
  rerender(
    <HarnessTimeline
      language="en"
      records={[
        { run_id: "r", sequence: 0, at_ms: 0, event: { event: "run_started" } },
        { run_id: "r", sequence: 1, at_ms: 0, event: { event: "tool_call", tool: "read_file", status: "ok" } },
        { run_id: "r", sequence: 2, at_ms: 0, event: { event: "future_kind" } },
      ]}
    />,
  );
  expect(screen.getByTestId("harness-record-0").textContent).toBe("Run started");
  expect(screen.getByTestId("harness-record-1").textContent).toContain("read_file · ok");
  expect(screen.getByTestId("harness-record-2").textContent).toBe("future_kind");
});
