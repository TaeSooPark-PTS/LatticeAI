import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { Plus, Scale } from "lucide-react";

import { decisionsApi, type Decision } from "@/api/decisions";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import { DecisionCard } from "./DecisionCard";
import { DecisionForm } from "./DecisionForm";
import { Problem, problemOf, useLanguage } from "./parts";

export function DecisionLedger() {
  const language = useLanguage();
  const [form, setForm] = React.useState<{ replaces: Decision | null } | null>(null);
  const loaded = useQuery({ queryKey: ["decisions"], queryFn: decisionsApi.list });
  const ledger = loaded.data?.data;
  return (
    <Card data-testid="decision-ledger">
      <CardHeader>
        <CardTitle className="flex flex-wrap items-center gap-2">
          <Scale className="h-4 w-4" /> {t(language, "decisions.ledger")}
          {ledger && ledger.due > 0 ? <Badge variant="warning">{t(language, "decisions.due", { count: ledger.due })}</Badge> : null}
        </CardTitle>
        <CardDescription>{t(language, "decisions.ledgerHint")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {form ? (
          <DecisionForm key={form.replaces?.decision_id ?? "new"} replaces={form.replaces} onDone={() => setForm(null)} />
        ) : (
          <Button className="self-start" onClick={() => setForm({ replaces: null })}>
            <Plus className="h-4 w-4" /> {t(language, "decisions.new")}
          </Button>
        )}
        {loaded.isPending ? <p role="status">{t(language, "decisions.loading")}</p> : null}
        <Problem text={problemOf(loaded.data, t(language, "decisions.failed"))} />
        {ledger?.decisions.length === 0 ? <p className="text-sm text-muted-foreground">{t(language, "decisions.none")}</p> : null}
        <ul className="flex flex-col gap-3">
          {ledger?.decisions.map((decision) => (
            <DecisionCard key={decision.decision_id} decision={decision} onReplace={(replaces) => setForm({ replaces })} />
          ))}
        </ul>
      </CardContent>
    </Card>
  );
}
