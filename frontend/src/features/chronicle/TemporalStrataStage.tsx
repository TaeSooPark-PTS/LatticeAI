import "@/i18n/studio";
import { t, type Language } from "@/i18n";
import { StudioObject } from "../spatial/StudioObject";

export function TemporalStrataStage({ language, date, count }: { language: Language; date: string; count: number }) {
  return <StudioObject asset="chronicle-strata" active={count > 0} label={t(language, "studio.day", { date, count })} />;
}
