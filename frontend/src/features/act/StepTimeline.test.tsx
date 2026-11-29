import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import "@/i18n/workspace";
import type { WorkflowStep } from "@/api/workflowRuns";
import StepTimeline from "./StepTimeline";

const step: WorkflowStep = {
  id: "load", kind: "tool", status: "failed", attempts: 2, manual_retries: 1, manual_retries_remaining: 2,
  started_at: 10, finished_at: 11.5, error: "Read failed.", receipt_count: 0,
  brain_references: ["note:visible"], can_approve: false, can_retry: true,
};

it("shows empty, timed, and untimed steps with only permitted actions", async () => {
  const onAction = vi.fn();
  const { rerender } = render(<StepTimeline steps={[]} language="en" pending={false} onAction={onAction} />);
  expect(screen.getByRole("status")).toBeTruthy();
  const steps = [
    step,
    { ...step, id: "approve", started_at: 10, finished_at: null, error: null, brain_references: [], can_retry: false, can_approve: true },
    { ...step, id: "pending", started_at: null, finished_at: null, can_retry: false },
  ];
  rerender(<StepTimeline steps={steps} language="en" pending={true} onAction={onAction} />);
  expect(screen.getByText(/1.50 s/)).toBeTruthy();
  expect(screen.getAllByText(/note:visible/)).toHaveLength(2);
  expect(screen.getAllByText("Read failed.")).toHaveLength(2);
  const approve = screen.getByRole("button", { name: "Approve step" });
  const retry = screen.getByRole("button", { name: "Retry step (2 left)" });
  expect(approve.hasAttribute("disabled")).toBe(true);
  expect(retry.hasAttribute("disabled")).toBe(true);
  rerender(<StepTimeline steps={steps} language="en" pending={false} onAction={onAction} />);
  await userEvent.click(approve);
  await userEvent.click(retry);
  expect(onAction.mock.calls).toEqual([[{ kind: "approve", step: "approve" }], [{ kind: "retry", step: "load" }]]);
});
