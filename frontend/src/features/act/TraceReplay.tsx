import { useState } from "react";
import type { WorkflowInspection, WorkflowStep } from "@/api/workflowRuns";
import { t, type Language } from "@/i18n";

function snapshot(step: WorkflowStep) {
  return [step.status, step.attempts, step.receipt_count].join(" / ");
}

export function TraceReplay({ run, language }: { run: WorkflowInspection; language: Language }) {
  const [steps, setSteps] = useState<WorkflowStep[]>([]);
  const [position, setPosition] = useState(0);
  const [invalid, setInvalid] = useState(false);
  const current = new Map(run.steps.map((step) => [step.id, snapshot(step)]));
  async function replay(file: File) {
    setPosition(0);
    setSteps([]);
    setInvalid(false);
    try {
      if (file.size > 4_194_304) throw new RangeError();
      const trace = JSON.parse(await file.text());
      if (trace.schema_version !== "lattice.workflow.trace.v2" || trace.run_id !== run.run_id ||
          trace.durable_id !== run.durable_id || !Array.isArray(trace.steps) ||
          !trace.steps.every((step: WorkflowStep) => typeof step.id === "string" && typeof step.status === "string" &&
            Number.isSafeInteger(step.attempts) && Number.isSafeInteger(step.receipt_count))) throw new TypeError();
      setSteps(trace.steps);
      setPosition(trace.steps.length);
    } catch {
      setInvalid(true);
    }
  }

  return (
    <details>
      <summary>{t(language, "act.inspector.replay")}</summary>
      <input type="file" accept=".json" aria-label={t(language, "act.inspector.replay")}
        onChange={(event) => { const file = event.target.files?.[0]; if (file) void replay(file); }} />
      {invalid ? <p role="alert">{t(language, "act.inspector.invalidTrace")}</p> : null}
      {steps.length > 0 ? (
        <div>
          <label>{t(language, "act.inspector.compare")}
            <input type="range" min={0} max={steps.length} value={position}
              onChange={(event) => setPosition(Number(event.target.value))} />
          </label>
          <ol>{steps.slice(0, position).map((step, index) => (
            <li key={index}>{step.id} · {snapshot(step)}
              {current.get(step.id) !== snapshot(step) ? <mark> → {current.get(step.id) ?? "—"}</mark> : null}
            </li>
          ))}</ol>
        </div>
      ) : null}
    </details>
  );
}
