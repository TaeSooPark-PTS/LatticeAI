import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { installSpeechModel, listSpeechModels, removeSpeechModel, type SpeechModel } from "@/api/speech";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import "@/i18n/voice";
import { useAppStore } from "@/store/appStore";

const size = (bytes: number) => `${Math.max(1, Math.round(bytes / 1_000_000)).toLocaleString()} MB`;
export const speechModelsKey = ["speechModels"];

function Model({ model }: { model: SpeechModel }) {
  const language = useAppStore((state) => state.language);
  const queries = useQueryClient();
  const [asking, setAsking] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const act = async (work: ReturnType<typeof installSpeechModel>) => {
    setAsking(false);
    const result = await work;
    setError(result.ok ? null : result.error || t(language, "voice.models.failed"));
    await queries.invalidateQueries({ queryKey: speechModelsKey });
  };
  const trouble = error ?? model.error;
  const installing = model.installing !== null;
  return (
    <li className="flex flex-col gap-2 rounded-md border border-border p-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0 flex-1">
          <strong>{model.title}</strong>
          <p className="text-xs text-muted-foreground">{t(language, `voice.kind.${model.kind}`)} · {size(model.bytes)} · {model.license}</p>
        </div>
        {model.installed ? (
          <Button size="sm" variant="outline" aria-label={t(language, "voice.models.removeNamed", { name: model.title })} onClick={() => void act(removeSpeechModel(model.name))}>{t(language, "voice.models.remove")}</Button>
        ) : (
          <Button size="sm" disabled={installing} aria-label={t(language, "voice.models.installNamed", { name: model.title })} onClick={() => setAsking(true)}>
            {t(language, installing ? "voice.models.installing" : "voice.models.install")}
          </Button>
        )}
      </div>
      {model.installing !== null ? <progress className="w-full" max={model.bytes} value={model.installing} aria-label={t(language, "voice.models.progress", { name: model.title })} /> : null}
      {asking ? (
        <section className="flex flex-col gap-2 rounded-md border border-warning/40 p-3" aria-label={t(language, "voice.models.ask", { name: model.title })}>
          <p>{t(language, "voice.models.download", { size: size(model.bytes), source: model.source })}</p>
          {model.notice ? <p>{model.notice}</p> : null}
          <div className="flex gap-2">
            <Button size="sm" onClick={() => void act(installSpeechModel(model.name, true))}>{t(language, model.notice ? "voice.models.agree" : "voice.models.confirm")}</Button>
            <Button size="sm" variant="outline" onClick={() => setAsking(false)}>{t(language, "voice.cancel")}</Button>
          </div>
        </section>
      ) : null}
      {trouble ? <p role="alert" className="text-xs text-destructive">{trouble}</p> : null}
    </li>
  );
}

export default function SpeechModels({ tasks }: { tasks?: string[] }) {
  const language = useAppStore((state) => state.language);
  const query = useQuery({
    queryKey: speechModelsKey,
    queryFn: listSpeechModels,
    refetchInterval: ({ state }) => (state.data?.data.models.some((model) => model.installing !== null) ? 1_000 : false),
  });
  const found = query.data?.data;
  if (!found) return <p role="status">{t(language, "voice.loading")}</p>;
  if (!found.available) return <p role="status">{t(language, "voice.unavailable")}</p>;
  const models = found.models.filter((model) => (tasks ? model.tasks?.some((task) => tasks.includes(task)) : model.kind !== "pack"));
  if (!models.length) return null;
  return (
    <section className="flex flex-col gap-2" aria-label={t(language, tasks ? "voice.models.pack" : "voice.models.title")}>
      <p className="text-sm text-muted-foreground">{t(language, tasks ? "voice.models.packHint" : "voice.models.hint")}</p>
      <ul className="flex flex-col gap-2">{models.map((model) => <Model key={model.name} model={model} />)}</ul>
    </section>
  );
}
