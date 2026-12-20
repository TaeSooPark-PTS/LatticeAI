import { readJourney } from "./captureDomain";
import "@/i18n/studio";
import { useQuery } from "@tanstack/react-query";
import { latticeApi } from "@/api/client";
import { t, type Language } from "@/i18n";
import { StudioObject } from "../spatial/StudioObject";

export function IngestionCrystal({ language }: { language: Language }) {
  const pipeline = useQuery({ queryKey: ["pipelineStatus"], queryFn: latticeApi.pipelineStatus, refetchInterval: 10000 });
  const journey = readJourney(pipeline.data?.data, {}, {});
  const states = journey.steps.map(step => step.state);
  const active = states.includes("working") || journey.received > journey.extracted;
  const key = states.includes("error") ? "studio.failed" : active ? "studio.ingesting" : "studio.intake";
  return <StudioObject asset="memory-prism" active={active} label={t(language, key)} />;
}
