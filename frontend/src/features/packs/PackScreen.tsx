import * as React from "react";
import "@/i18n/plugins";
import "@/features/plugins/plugins.css";
import { answerPackQuestion, getPackRun, startPack, type Pack, type PackQuestion, type Text } from "@/api/packs";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { PluginFrame } from "@/features/plugins/PluginFrame";
import { readPluginScreen } from "@/features/plugins/pluginProtocol";
import { Question } from "./PackRunner";

const LOOK_MS = 150;

export function PackScreen({ pack }: { pack: Pack }) {
  const language = useAppStore((state) => state.language);
  const [questions, setQuestions] = React.useState<PackQuestion[]>([]);
  const gone = React.useRef(false);
  React.useEffect(() => {
    gone.current = false;
    return () => { gone.current = true; };
  }, []);
  const { manifest } = pack;
  const result = readPluginScreen({
    id: manifest.id,
    name: manifest.name[language as keyof Text],
    installed: pack.installed,
    enabled: pack.enabled,
    provides: { actions: manifest.actions.map((action) => action.name) },
    ui: pack.ui,
  }, window.location.origin);
  if (!result) return null;
  if (!result.ok) return <p role="alert" className="text-sm">{t(language, `plugins.refused.${result.problem}`, { name: result.name })}</p>;

  const run = async (action: string, input: Record<string, unknown>) => {
    const failed = { ok: false, data: null };
    const started = await startPack(manifest.id, {
      action, input, files: [], locale: useAppStore.getState().language, utc_offset_minutes: -new Date().getTimezoneOffset(),
    });
    if (!started.ok) return failed;
    while (!gone.current) {
      const seen = await getPackRun(started.data.run);
      if (!seen.ok) return failed;
      const own = seen.data.run;
      const asked = own.status === "running" ? seen.data.questions : [];
      setQuestions((all) => [...all.filter((one) => one.run !== own.id), ...asked]);
      if (own.status === "done") return { ok: true, data: { output: own.result?.output, files: own.result?.files.length ?? 0 } };
      if (own.status === "failed") return failed;
      await new Promise((resolve) => window.setTimeout(resolve, LOOK_MS));
    }
    return failed;
  };

  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t(language, "plugins.hint")}</p>
      <PluginFrame screen={result.screen} run={run} />
      {questions.map((question) => (
        <Question key={question.id} question={question} onAnswer={(approve) => void answerPackQuestion(question.id, approve)} />
      ))}
    </div>
  );
}
