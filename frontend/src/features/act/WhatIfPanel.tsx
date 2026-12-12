import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Calculator, FolderOpen, Plus, Save, Trash2 } from "lucide-react";

import { apiBase, workspaceHeaders } from "@/api/base";
import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";

type CostOptionDraft = {
  id: string;
  label: string;
  fixed: string;
  per_unit: string;
  currency: string;
  unit: string;
  evidence?: string[];
};

type Ranking = {
  quantity: string;
  lines: Array<{ model_id: string; total: string; receipt: { label: string; formula: string } }>;
};

type WhatIfResult = {
  withheld?: boolean;
  message?: string;
  breakpoints?: Array<{ left: string; right: string; quantity: string; exact?: boolean }>;
  rankings?: Ranking[];
};

type SavedScenarioSummary = {
  scenario_id: string;
  title: string;
};

function createInitialOptions(language: Language): CostOptionDraft[] {
  return [
    { id: "opt-a", label: t(language, "act.whatif.defaultOption", { index: 1 }), fixed: "100000", per_unit: "1000", currency: "KRW", unit: "ea" },
    { id: "opt-b", label: t(language, "act.whatif.defaultOption", { index: 2 }), fixed: "0", per_unit: "2000", currency: "KRW", unit: "ea" },
  ];
}

function parseQuantities(raw: string): string[] {
  return raw
    .split(",")
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
}

export function WhatIfPanel({ language }: { language: Language }) {
  const qc = useQueryClient();
  const [title, setTitle] = React.useState("");
  const [options, setOptions] = React.useState<CostOptionDraft[]>(() => createInitialOptions(language));
  const [quantitiesText, setQuantitiesText] = React.useState("50, 100, 200");
  const [result, setResult] = React.useState<WhatIfResult | null>(null);
  const [status, setStatus] = React.useState<{ ok: boolean; text: string } | null>(null);

  const savedQuery = useQuery({
    queryKey: ["whatIfScenarios"],
    queryFn: latticeApi.listWhatIfScenarios,
  });

  const buildModels = () =>
    options.map((opt, idx) => ({
      id: opt.id,
      label: opt.label.trim() || t(language, "act.whatif.defaultOption", { index: idx + 1 }),
      fixed: opt.fixed.trim() || "0",
      per_unit: opt.per_unit.trim() || "0",
      currency: opt.currency.trim() || "KRW",
      unit: opt.unit.trim() || "ea",
      evidence: opt.evidence?.filter(Boolean) ?? [],
    }));

  const download = useMutation({
    mutationFn: async () => {
      const headers = workspaceHeaders();
      const mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
      const response = await fetch((await apiBase()) + "/api/brain/whatif/compute", {
        method: "POST", credentials: "include", redirect: "error",
        headers: { ...headers, "Content-Type": "application/json", Accept: mime },
        body: JSON.stringify({ models: buildModels(), quantities: parseQuantities(quantitiesText) }),
      });
      if (!response.ok || response.headers.get("content-type") !== mime) throw new Error("XLSX " + response.status);
      const anchor = document.createElement("a");
      anchor.href = URL.createObjectURL(await response.blob());
      anchor.download = "what-if.xlsx";
      try { anchor.click(); } finally { URL.revokeObjectURL(anchor.href); }
    },
    onError: (error) => setStatus({ ok: false, text: t(language, "act.whatif.failed", { detail: error.message }) }),
  });

  const compute = useMutation({
    mutationFn: () =>
      latticeApi.computeWhatIf({
        models: buildModels(),
        quantities: parseQuantities(quantitiesText),
      }),
    onSuccess: (res) => {
      if (!res.ok) {
        setStatus({ ok: false, text: t(language, "act.whatif.failed", { detail: res.error || String(res.status) }) });
        return;
      }
      setStatus(null);
      setResult(res.data as WhatIfResult);
    },
  });

  const saveScenario = useMutation({
    mutationFn: () =>
      latticeApi.saveWhatIfScenario({
        title: title.trim() || t(language, "act.whatif.defaultScenario"),
        models: buildModels(),
        assumptions: parseQuantities(quantitiesText).map((qty) => ({
          name: "quantity",
          value: qty,
          unit: options[0]?.unit || "ea",
        })),
      }),
    onSuccess: async (res) => {
      await qc.invalidateQueries({ queryKey: ["whatIfScenarios"] });
      setStatus({
        ok: res.ok,
        text: res.ok
          ? t(language, "act.whatif.saved")
          : t(language, "act.whatif.failed", { detail: res.error || String(res.status) }),
      });
    },
  });

  const loadScenario = useMutation({
    mutationFn: (scenarioId: string) => latticeApi.loadWhatIfScenario(scenarioId),
    onSuccess: (res) => {
      if (!res.ok) {
        setStatus({ ok: false, text: t(language, "act.whatif.failed", { detail: res.error || String(res.status) }) });
        return;
      }
      const data = res.data as {
        scenario?: { title?: string; models?: CostOptionDraft[]; assumptions?: Array<{ name: string; value: string }> };
        result?: WhatIfResult;
      };
      if (data.scenario?.assumptions) setQuantitiesText(data.scenario.assumptions.filter((item) => item.name === "quantity").map((item) => item.value).join(", "));
      if (data.scenario?.title) setTitle(data.scenario.title);
      if (Array.isArray(data.scenario?.models) && data.scenario.models.length > 0) {
        setOptions(
          data.scenario.models.map((m, idx) => ({
            id: m.id || `opt-${idx + 1}`,
            label: m.label || t(language, "act.whatif.defaultOption", { index: idx + 1 }),
            fixed: String(m.fixed ?? "0"),
            per_unit: String(m.per_unit ?? "0"),
            currency: m.currency || "KRW",
            unit: m.unit || "ea",
            evidence: m.evidence,
          })),
        );
      }
      setResult(data.result ?? null);
      setStatus({ ok: true, text: t(language, "act.whatif.loaded") });
    },
  });

  const updateOption = (index: number, patch: Partial<CostOptionDraft>) => {
    setOptions((prev) => prev.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
  };

  const savedScenarios = asArray<SavedScenarioSummary>(
    (savedQuery.data?.data as Record<string, unknown> | undefined)?.scenarios,
  );

  return (
    <Card data-testid="whatif-panel">
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Calculator className="h-4 w-4" /> {t(language, "act.whatif.title")}
        </CardTitle>
        <CardDescription>{t(language, "act.whatif.subtitle")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        <Input
          aria-label={t(language, "act.whatif.scenarioPlaceholder")}
          data-testid="whatif-title"
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          placeholder={t(language, "act.whatif.scenarioPlaceholder")}
        />
        <fieldset className="space-y-2" disabled={compute.isPending || loadScenario.isPending} onChange={() => setResult(null)}>
          {options.map((opt, idx) => (
            <div key={opt.id} className="grid gap-2 rounded-lg border border-border p-2 sm:grid-cols-6">
              <Input
                aria-label={t(language, "act.whatif.optionLabel")}
                value={opt.label}
                onChange={(event) => updateOption(idx, { label: event.target.value })}
                placeholder={t(language, "act.whatif.optionLabel")}
              />
              <Input
                aria-label={t(language, "act.whatif.fixed")}
                value={opt.fixed}
                onChange={(event) => updateOption(idx, { fixed: event.target.value })}
                placeholder={t(language, "act.whatif.fixed")}
              />
              <Input
                aria-label={t(language, "act.whatif.perUnit")}
                value={opt.per_unit}
                onChange={(event) => updateOption(idx, { per_unit: event.target.value })}
                placeholder={t(language, "act.whatif.perUnit")}
              />
              <Input
                aria-label={t(language, "act.whatif.currency")}
                value={opt.currency}
                onChange={(event) => updateOption(idx, { currency: event.target.value })}
                placeholder={t(language, "act.whatif.currency")}
              />
              <Input
                aria-label={t(language, "act.whatif.unit")}
                value={opt.unit}
                onChange={(event) => updateOption(idx, { unit: event.target.value })}
                placeholder={t(language, "act.whatif.unit")}
              />
              <Input
                aria-label={t(language, "act.whatif.evidence")}
                placeholder={t(language, "act.whatif.evidence")}
                value={opt.evidence?.join(" · ") ?? ""}
                onChange={(event) => updateOption(idx, { evidence: [event.target.value] })}
              />
              {options.length > 2 ? (
                <Button
                  size="sm"
                  variant="ghost"
                  type="button"
                  onClick={() => { setResult(null); setOptions((prev) => prev.filter((_, i) => i !== idx)); }}
                >
                  <Trash2 className="h-3.5 w-3.5" />
                  <span className="sr-only">{t(language, "act.whatif.removeOption")}</span>
                </Button>
              ) : null}
            </div>
          ))}
          <Input
            aria-label={t(language, "act.whatif.quantitiesPlaceholder")}
            data-testid="whatif-quantities"
            value={quantitiesText}
            onChange={(event) => setQuantitiesText(event.target.value)}
            placeholder={t(language, "act.whatif.quantitiesPlaceholder")}
          />
        </fieldset>
        <div className="flex flex-wrap gap-2">
          <Button
            size="sm"
            variant="outline"
            type="button"
            data-testid="whatif-add-option"
            disabled={compute.isPending || loadScenario.isPending}
            onClick={() => {
              setResult(null);
              setOptions((prev) => [
                ...prev,
                {
                  id: crypto.randomUUID(),
                  label: t(language, "act.whatif.defaultOption", { index: prev.length + 1 }),
                  fixed: "0",
                  per_unit: "0",
                  currency: prev[0]?.currency || "KRW",
                  unit: prev[0]?.unit || "ea",
                },
              ]);
            }}
          >
            <Plus className="mr-1 h-3.5 w-3.5" />
            {t(language, "act.whatif.addOption")}
          </Button>
          <Button
            size="sm"
            type="button"
            data-testid="whatif-compute"
            disabled={compute.isPending || loadScenario.isPending}
            onClick={() => compute.mutate()}
          >
            {t(language, "act.whatif.compute")}
          </Button>
          <Button
            size="sm"
            variant="outline"
            type="button"
            data-testid="whatif-save"
            disabled={saveScenario.isPending}
            onClick={() => saveScenario.mutate()}
          >
            <Save className="mr-1 h-3.5 w-3.5" />
            {t(language, "act.whatif.save")}
          </Button>
        </div>

        {status ? (
          <p role="status" data-testid="whatif-status" className={status.ok ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
            {status.text}
          </p>
        ) : null}

        {result ? (
          <div className="space-y-2 rounded-lg border border-border bg-muted/20 p-3" data-testid="whatif-result">
            {result.withheld ? (
              <Badge variant="warning">
                {t(language, "act.whatif.withheld", { reason: result.message || "mismatch" })}
              </Badge>
            ) : (
              <>
                <div className="space-y-1">
                  <p className="text-xs font-semibold">{t(language, "act.whatif.breakpoints")}</p>
                  {asArray(result.breakpoints).length === 0 ? (
                    <p className="text-xs text-muted-foreground">{t(language, "act.whatif.noBreakpoints")}</p>
                  ) : (
                    <ul className="space-y-1 text-xs">
                      {asArray<{ left: string; right: string; quantity: string }>(result.breakpoints).map((bp, idx) => (
                        <li key={idx} className="font-mono">
                          {`${bp.left} ↔ ${bp.right} @ ${bp.quantity}`}
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
                {asArray(result.rankings).length > 0 ? (
                  <div className="space-y-1 border-t border-border pt-2">
                    <Button type="button" size="sm" disabled={download.isPending} onClick={() => download.mutate()}>{t(language, "act.whatif.export")}</Button>
                    <p className="text-xs font-semibold">{t(language, "act.whatif.rankings")}</p>
                    <ul className="space-y-1 text-xs">
                      {asArray<Ranking>(result.rankings).map((row, idx) => (
                        <li key={idx} className="font-mono">
                          {t(language, "act.whatif.rankingRow", {
                            quantity: row.quantity,
                            items: row.lines.map((line) => line.receipt.label + "=" + line.total + " (" + line.receipt.formula + ")").join(" · "),
                          })}
                        </li>
                      ))}
                    </ul>
                  </div>
                ) : null}
              </>
            )}
          </div>
        ) : null}

        {savedScenarios.length > 0 ? (
          <div className="space-y-1 border-t border-border pt-2" data-testid="whatif-saved-list">
            <p className="text-xs font-semibold">{t(language, "act.whatif.savedList")}</p>
            <ul className="space-y-1">
              {savedScenarios.map((item) => (
                <li key={item.scenario_id} className="flex items-center justify-between gap-2 text-xs">
                  <span className="truncate">{item.title}</span>
                  <Button
                    size="sm"
                    variant="ghost"
                    type="button"
                    data-testid={`whatif-load-${item.scenario_id}`}
                    onClick={() => loadScenario.mutate(item.scenario_id)}
                    className="h-7 text-xs"
                  >
                    <FolderOpen className="mr-1 h-3 w-3" />
                    {t(language, "act.whatif.load")}
                  </Button>
                </li>
              ))}
            </ul>
          </div>
        ) : null}
      </CardContent>
    </Card>
  );
}
