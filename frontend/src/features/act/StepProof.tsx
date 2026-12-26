import { useMutation } from "@tanstack/react-query";

import type { ApiResult } from "@/api/base";
import type { StepProofs } from "@/api/client";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { downloadJson } from "./actHelpers";

function verdict(proof: StepProofs, language: Language) {
  if (!proof.intact) return t(language, "act.proof.broken");
  if (proof.steps === 0) return t(language, "act.proof.none");
  return [
    t(language, "act.proof.intact", { steps: proof.steps }),
    proof.unfinished ? t(language, "act.proof.unfinished", { steps: proof.unfinished }) : "",
    proof.unmet ? t(language, "act.proof.unmet", { steps: proof.unmet }) : "",
  ].filter(Boolean).join(" ");
}

export function StepProof({ load, name, language }: {
  load: () => Promise<ApiResult<StepProofs | null>>;
  name: string;
  language: Language;
}) {
  const check = useMutation({ mutationFn: load });
  const proof = check.data?.ok ? check.data.data : null;
  const failed = check.isError || (check.data && !proof);
  return (
    <div className="space-y-1">
      <div className="flex flex-wrap gap-2">
        <Button size="sm" variant="ghost" type="button" disabled={check.isPending} onClick={() => check.mutate()}>
          {t(language, "act.proof.check")}
        </Button>
        {proof?.steps ? (
          <Button size="sm" variant="ghost" type="button" onClick={() => downloadJson(proof, `${name}-proof`)}>
            {t(language, "act.proof.save")}
          </Button>
        ) : null}
      </div>
      {proof ? (
        <p role={proof.intact ? "status" : "alert"} className={proof.intact ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
          {verdict(proof, language)}
        </p>
      ) : null}
      {failed ? <p role="alert" className="text-xs text-destructive">{t(language, "act.proof.unavailable")}</p> : null}
    </div>
  );
}
