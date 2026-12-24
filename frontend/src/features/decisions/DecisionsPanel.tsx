import { BranchPanel } from "./BranchPanel";
import { CalibrationPanel } from "./CalibrationPanel";
import { DecisionLedger } from "./DecisionLedger";

export function DecisionsPanel() {
  return (
    <div className="flex flex-col gap-4">
      <DecisionLedger />
      <CalibrationPanel />
      <BranchPanel />
    </div>
  );
}
