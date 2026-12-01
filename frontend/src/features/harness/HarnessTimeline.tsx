import type { HarnessRecord } from "@/api/harness";
import { t, type Language } from "@/i18n";
import "@/i18n/harness";
import { recordDetail } from "./harnessHelpers";

export function HarnessTimeline({ records, language }: { records: HarnessRecord[]; language: Language }) {
  if (records.length === 0) {
    return <p role="status" className="text-sm text-muted-foreground">{t(language, "harness.timeline.empty")}</p>;
  }
  return (
    <ol className="m-0 list-none divide-y divide-border rounded-md border border-border p-0" aria-label={t(language, "harness.timeline.title")}>
      {records.map((record) => {
        const detail = recordDetail(record);
        return (
          <li key={record.sequence} className="flex flex-wrap items-baseline justify-between gap-2 px-3 py-2 text-sm" data-testid={`harness-record-${record.sequence}`}>
            <span className="font-medium">{t(language, `harness.event.${record.event.event}`, { defaultValue: record.event.event })}</span>
            {detail ? <span className="min-w-0 break-all text-xs text-muted-foreground">{detail}</span> : null}
          </li>
        );
      })}
    </ol>
  );
}
