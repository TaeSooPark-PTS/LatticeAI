import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { Target } from "lucide-react";

import { decisionsApi, type Calibration, type CalibrationScope } from "@/api/decisions";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import { Field, Problem, problemOf, selectClass, useLanguage } from "./parts";

const SIDE = 200;

function useCalibration(scope: CalibrationScope) {
  return useQuery({
    queryKey: ["decisions", "calibration", scope],
    queryFn: () => decisionsApi.calibration(scope),
  });
}

export function CalibrationReminder({ probability }: { probability: string }) {
  const language = useLanguage();
  const loaded = useCalibration("personal");
  const value = Number(probability);
  const bin = probability.trim() ? loaded.data?.data?.curve?.find((item) => item.from <= value && value <= item.to) : undefined;
  if (!bin) return null;
  return <p className="text-xs text-muted-foreground">{t(language, "decisions.calibration.before", bin)}</p>;
}

function Curve({ curve }: { curve: Calibration["curve"] }) {
  const language = useLanguage();
  const most = Math.max(...curve.map((bin) => bin.count));
  const points = curve.map((bin) => ({
    x: Number(bin.stated) * SIDE / 100,
    y: SIDE - Number(bin.happened) * SIDE / 100,
    r: 4 + 5 * Math.sqrt(bin.count / most),
  }));
  return (
    <div className="flex flex-wrap items-start gap-6">
      <svg viewBox={`-10 -10 ${SIDE + 20} ${SIDE + 20}`} className="h-52 w-52 text-primary" aria-hidden="true">
        <rect width={SIDE} height={SIDE} fill="none" className="stroke-border" />
        <line x1={0} y1={SIDE} x2={SIDE} y2={0} className="stroke-muted-foreground" strokeDasharray="4 4" />
        <polyline points={points.map(({ x, y }) => `${x},${y}`).join(" ")} fill="none" stroke="currentColor" strokeWidth={2} />
        {points.map(({ x, y, r }) => <circle key={x} cx={x} cy={y} r={r} fill="currentColor" />)}
      </svg>
      <table className="text-sm tabular-nums">
        <caption className="pb-1 text-left text-xs text-muted-foreground">{t(language, "decisions.calibration.curve")}</caption>
        <thead>
          <tr>
            {["range", "stated", "happened", "count"].map((name) => (
              <th key={name} scope="col" className="pr-4 text-left font-medium">{t(language, `decisions.calibration.${name}`)}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {curve.map((bin) => (
            <tr key={bin.from}>
              <th scope="row" className="pr-4 text-left font-normal">{bin.from}–{bin.to}%</th>
              <td className="pr-4">{bin.stated}%</td>
              <td className="pr-4">{bin.happened}%</td>
              <td>{bin.count}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function CalibrationPanel() {
  const language = useLanguage();
  const [scope, setScope] = React.useState<CalibrationScope>("personal");
  const loaded = useCalibration(scope);
  const found = loaded.data?.data;
  const says = (name: string) => t(language, `decisions.calibration.${name}`, {
    count: found!.count,
    needed: found!.needed,
    sureness: found!.sureness!,
    right: found!.right!,
    stated: found!.stated!,
    happened: found!.happened!,
  });
  return (
    <Card data-testid="calibration">
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><Target className="h-4 w-4" /> {t(language, "decisions.calibration")}</CardTitle>
        <CardDescription>{t(language, "decisions.calibration.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 text-sm">
        <Field label={t(language, "decisions.calibration.scope")}>
          {(id) => (
            <select id={id} className={selectClass} value={scope} onChange={(event) => setScope(event.target.value as CalibrationScope)}>
              <option value="personal">{t(language, "decisions.calibration.personal")}</option>
              <option value="team">{t(language, "decisions.calibration.team")}</option>
            </select>
          )}
        </Field>
        <Problem text={problemOf(loaded.data, t(language, "decisions.failed"))} />
        {found?.count === 0 ? <p>{t(language, "decisions.calibration.none")}</p> : null}
        {found && found.count > 0 ? (
          <>
            <p className="font-medium">{says(found.confidence)}</p>
            {found.leaning === "not_enough" ? null : <p>{says(found.leaning)}</p>}
            <div>
              <p>{t(language, "decisions.calibration.brier", { score: found.brier! })}</p>
              <p className="text-xs text-muted-foreground">
                {t(language, "decisions.calibration.brierHint", { reference: found.reference_brier! })}
              </p>
            </div>
            <Curve curve={found.curve} />
          </>
        ) : null}
      </CardContent>
    </Card>
  );
}
