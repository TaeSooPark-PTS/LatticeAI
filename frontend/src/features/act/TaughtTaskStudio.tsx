import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Play, Plus, Sparkles, Trash2 } from "lucide-react";

import { latticeApi } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { asArray } from "@/lib/utils";
import { t, type Language } from "@/i18n";
import { RuleSuggestions, type SuggestedRule } from "./RuleSuggestions";

type FieldKind = "person" | "date" | "amount" | "text";

type DraftField = {
  name: string;
  kind: FieldKind;
  unknown_value: string;
};

type SavedExample = { id: string; source_text?: string | null; expected?: Record<string, string> };

type TrialCase = {
  example_id: string;
  source: string;
  proposed: Array<{ name: string; value: string; evidence: string | null }>;
  expected: Record<string, string>;
};

type SpecDetail = {
  spec?: { spec_id: string; title: string; latest_revision: number; active_revision?: number | null };
  latest?: {
    revision: number;
    body?: {
      fields?: Array<{ name: string; kind: FieldKind; unknown_value: string }>;
      rules?: Array<{ id: string; field?: string | null; text: string }>;
      suggestions?: SuggestedRule[];
      examples?: SavedExample[];
    };
  };
};

export function CreateTaskSpecForm({
  language,
  onCreated,
}: {
  language: Language;
  onCreated: (specId?: string) => void;
}) {
  const qc = useQueryClient();
  const [title, setTitle] = React.useState("");
  const [fields, setFields] = React.useState<DraftField[]>([
    { name: "owner", kind: "person", unknown_value: "미정" },
    { name: "due", kind: "date", unknown_value: "미정" },
  ]);
  const [status, setStatus] = React.useState<{ ok: boolean; text: string } | null>(null);

  const create = useMutation({
    mutationFn: () =>
      latticeApi.createTaskSpec({
        title: title.trim(),
        spec: {
          goal: title.trim(),
          fields: fields
            .filter((f) => f.name.trim().length > 0)
            .map((f) => ({
              name: f.name.trim(),
              label: f.name.trim(),
              kind: f.kind,
              required: true,
              unknown_value: f.unknown_value.trim() || "미정",
              require_evidence: true,
            })),
          rules: [],
        },
      }),
    onSuccess: async (result) => {
      await qc.invalidateQueries({ queryKey: ["taskSpecs"] });
      if (!result.ok) {
        setStatus({ ok: false, text: t(language, "act.taught.actionFailed", { detail: result.error || String(result.status) }) });
        return;
      }
      setStatus({ ok: true, text: t(language, "act.taught.created") });
      setTitle("");
      const createdId = (result.data as Record<string, unknown> | undefined)?.spec_id;
      onCreated(typeof createdId === "string" ? createdId : undefined);
    },
  });

  const updateField = (index: number, patch: Partial<DraftField>) => {
    setFields((prev) => prev.map((item, idx) => (idx === index ? { ...item, ...patch } : item)));
  };

  const valid = title.trim().length > 0 && fields.some((f) => f.name.trim().length > 0);

  return (
    <div className="space-y-3 rounded-xl border border-border bg-muted/20 p-3" data-testid="task-spec-create-form">
      <p className="text-xs font-semibold">{t(language, "act.taught.createTitle")}</p>
      <Input
        data-testid="task-spec-title-input"
        value={title}
        onChange={(event) => setTitle(event.target.value)}
        placeholder={t(language, "act.taught.titlePlaceholder")}
      />
      <div className="space-y-2">
        {fields.map((field, index) => (
          <div key={index} className="flex flex-wrap items-center gap-2">
            <Input
              aria-label={t(language, "act.taught.fieldNamePlaceholder")}
              value={field.name}
              onChange={(event) => updateField(index, { name: event.target.value })}
              placeholder={t(language, "act.taught.fieldNamePlaceholder")}
              className="min-w-[8rem] flex-1"
            />
            <select
              aria-label={field.name || t(language, "act.taught.fieldKindLabel")}
              value={field.kind}
              onChange={(event) => updateField(index, { kind: event.target.value as FieldKind })}
              className="h-9 rounded-md border border-border bg-background px-2 text-xs"
            >
              {(["person", "date", "amount", "text"] as const).map((kind) => (
                <option key={kind} value={kind}>{t(language, `act.taught.kind.${kind}`)}</option>
              ))}
            </select>
            <Input
              value={field.unknown_value}
              onChange={(event) => updateField(index, { unknown_value: event.target.value })}
              placeholder={t(language, "act.taught.unknownPlaceholder")}
              className="w-24"
            />
            {fields.length > 1 ? (
              <Button
                size="sm"
                variant="ghost"
                type="button"
                onClick={() => setFields((prev) => prev.filter((_, idx) => idx !== index))}
              >
                <Trash2 className="h-3.5 w-3.5" />
                <span className="sr-only">{t(language, "act.taught.removeField")}</span>
              </Button>
            ) : null}
          </div>
        ))}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          type="button"
          onClick={() => setFields((prev) => [...prev, { name: "", kind: "text", unknown_value: "미정" }])}
        >
          <Plus className="mr-1 h-3.5 w-3.5" />
          {t(language, "act.taught.addField")}
        </Button>
        <Button
          size="sm"
          type="button"
          data-testid="task-spec-create-submit"
          disabled={!valid || create.isPending}
          onClick={() => create.mutate()}
        >
          {t(language, "act.taught.createSubmit")}
        </Button>
      </div>
      {status ? (
        <p role="status" className="text-xs text-destructive">
          {status.text}
        </p>
      ) : null}
    </div>
  );
}

export function TaskSpecStudio({
  specId,
  language,
}: {
  specId: string;
  language: Language;
}) {
  const qc = useQueryClient();
  const detail = useQuery({
    queryKey: ["taskSpecDetail", specId],
    queryFn: () => latticeApi.getTaskSpec(specId),
  });
  const payload = (detail.data?.data || {}) as SpecDetail;
  const specFields = asArray<{ name: string; kind: FieldKind; unknown_value: string }>(payload.latest?.body?.fields);
  const rules = asArray<{ id: string; field?: string | null; text: string }>(payload.latest?.body?.rules);
  const examples = asArray<SavedExample>(payload.latest?.body?.examples).filter((example) => example.source_text);
  const latestRevision = payload.latest?.revision ?? payload.spec?.latest_revision ?? 1;

  const [lastCorrection, setLastCorrection] = React.useState<string>("");
  const [selectedField, setSelectedField] = React.useState("");
  const [beforeVal, setBeforeVal] = React.useState("");
  const [afterVal, setAfterVal] = React.useState("");
  const [reason, setReason] = React.useState("");
  const [trialSource, setTrialSource] = React.useState("");
  const [trialValue, setTrialValue] = React.useState("");
  const [trialEvidence, setTrialEvidence] = React.useState("");
  const [trialExpected, setTrialExpected] = React.useState("");
  const [kept, setKept] = React.useState<TrialCase[]>([]);
  const [feedback, setFeedback] = React.useState<{ ok: boolean; text: string } | null>(null);

  const activeField = selectedField || specFields[0]?.name || "";

  const typedCase = (): TrialCase => ({
    example_id: `ui-trial-${kept.length + 1}`,
    source: trialSource.trim(),
    proposed: [{ name: activeField, value: trialValue.trim(), evidence: trialEvidence.trim() || null }],
    expected: { [activeField]: trialExpected.trim() || trialValue.trim() },
  });
  const keepCase = () => {
    setKept([...kept, typedCase()]);
    setTrialSource("");
    setTrialValue("");
    setTrialEvidence("");
    setTrialExpected("");
  };
  const loadExample = (example: SavedExample) => {
    const [field, expected] = Object.entries(example.expected ?? {})[0] ?? [activeField, ""];
    setSelectedField(field);
    setTrialSource(String(example.source_text));
    setTrialExpected(expected);
  };

  const correct = useMutation({
    mutationFn: () =>
      latticeApi.correctTaskSpec(specId, {
        revision: latestRevision,
        correction: {
          field: activeField,
          before: beforeVal,
          after: afterVal,
          reason,
        },
      }),
    onSuccess: async (result) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["taskSpecDetail", specId] }),
        qc.invalidateQueries({ queryKey: ["taskSpecs"] }),
      ]);
      if (!result.ok) {
        setFeedback({ ok: false, text: t(language, "act.taught.actionFailed", { detail: result.error || String(result.status) }) });
        return;
      }
      setLastCorrection([activeField, beforeVal, "→", afterVal].join(" "));
      setBeforeVal("");
      setAfterVal("");
      setReason("");
      setFeedback({ ok: true, text: t(language, "act.taught.corrected") });
    },
  });

  const runTrial = useMutation({
    mutationFn: () =>
      latticeApi.trialTaskSpec(specId, {
        revision: latestRevision,
        cases: trialSource.trim() ? [...kept, typedCase()] : kept,
      }),
    onSuccess: async (result) => {
      await qc.invalidateQueries({ queryKey: ["taskSpecDetail", specId] });
      if (!result.ok) {
        setFeedback({ ok: false, text: t(language, "act.taught.actionFailed", { detail: result.error || String(result.status) }) });
        return;
      }
      const raw = (result.data ?? {}) as Record<string, unknown>;
      const report = (raw.trial ?? raw.trial_report ?? raw) as Record<string, unknown>;
      const cases = asArray<{ passed: boolean; mismatches: string[]; injection_flags: string[] }>(report.cases);
      const passed = cases.length ? cases.filter((item) => item.passed).length : Number(report.passed ?? 0);
      const total = cases.length || Number(report.total ?? 1);
      const ok = cases.length ? report.passed === true && passed === total : Boolean(report.all_passed);
      const reasons = cases.flatMap((item) => [...asArray<string>(item.mismatches), ...asArray<string>(item.injection_flags)]);
      setFeedback({
        ok,
        text: [t(language, ok ? "act.taught.trialPassed" : "act.taught.trialFailed", { passed, total }), ...reasons].join(" · "),
      });
    },
  });

  const activate = useMutation({
    mutationFn: () => latticeApi.activateTaskSpec(specId, latestRevision),
    onSuccess: async (result) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["taskSpecDetail", specId] }),
        qc.invalidateQueries({ queryKey: ["taskSpecs"] }),
      ]);
      setFeedback({
        ok: result.ok,
        text: result.ok
          ? t(language, "act.taught.activated")
          : t(language, "act.taught.actionFailed", { detail: result.error || String(result.status) }),
      });
    },
  });

  return (
    <div className="mt-2 space-y-3 rounded-lg border border-border bg-muted/20 p-3" data-testid="task-spec-studio">
      <div className="space-y-1">
        <p className="text-xs font-semibold">
          {t(language, "act.taught.rulesHeading", { count: rules.length })}
        </p>
        {rules.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t(language, "act.taught.noRules")}</p>
        ) : (
          <ul className="space-y-1">
            {rules.map((rule) => (
              <li key={rule.id} className="rounded border border-border bg-background px-2 py-1 text-xs">
                {rule.field ? <Badge variant="muted" className="mr-1.5 text-[10px]">{rule.field}</Badge> : null}
                <span>{rule.text}</span>
              </li>
            ))}
          </ul>
        )}
      </div>

      <RuleSuggestions specId={specId} suggestions={asArray<SuggestedRule>(payload.latest?.body?.suggestions)} language={language} />

      {specFields.length > 0 ? (
        <>
          <div className="space-y-2 border-t border-border pt-2">
            <p className="flex items-center gap-1 text-xs font-semibold">
              <Sparkles className="h-3.5 w-3.5" />
              {t(language, "act.taught.correctHeading")}
            </p>
            <div className="grid gap-2 sm:grid-cols-3">
              <select
                aria-label={t(language, "act.taught.fieldNamePlaceholder")}
                data-testid="task-spec-field-select"
                value={activeField}
                onChange={(event) => setSelectedField(event.target.value)}
                className="h-9 rounded-md border border-border bg-background px-2 text-xs"
              >
                {specFields.map((field) => (
                  <option key={field.name} value={field.name}>{field.name}</option>
                ))}
              </select>
              <Input
                data-testid="task-spec-before"
                value={beforeVal}
                onChange={(event) => setBeforeVal(event.target.value)}
                placeholder={t(language, "act.taught.beforePlaceholder")}
              />
              <Input
                data-testid="task-spec-after"
                value={afterVal}
                onChange={(event) => setAfterVal(event.target.value)}
                placeholder={t(language, "act.taught.afterPlaceholder")}
              />
            </div>
            <div className="flex flex-wrap gap-2">
              <Input
                data-testid="task-spec-reason"
                value={reason}
                onChange={(event) => setReason(event.target.value)}
                placeholder={t(language, "act.taught.reasonPlaceholder")}
                className="min-w-[12rem] flex-1"
              />
              <Button
                size="sm"
                variant="outline"
                type="button"
                data-testid="task-spec-correct-submit"
                disabled={correct.isPending}
                onClick={() => correct.mutate()}
              >
                {t(language, "act.taught.correctSubmit")}
              </Button>
            </div>
          </div>

          <div className="space-y-2 border-t border-border pt-2">
            <p className="text-xs font-semibold">{t(language, "act.taught.trialHeading")}</p>
            <p className="text-xs text-muted-foreground">{t(language, "act.taught.trialAll")}</p>
            {examples.map((example) => (
              <Button key={example.id} size="sm" variant="ghost" type="button" onClick={() => loadExample(example)}>
                {t(language, "act.taught.loadExample", { id: example.id })}
              </Button>
            ))}
            {kept.length ? <p className="text-xs" data-testid="task-spec-kept-cases">{t(language, "act.taught.keptCases", { count: kept.length })}</p> : null}
            <Textarea
              data-testid="task-spec-trial-source"
              value={trialSource}
              onChange={(event) => setTrialSource(event.target.value)}
              placeholder={t(language, "act.taught.trialSourcePlaceholder")}
              rows={2}
            />
            <div className="grid gap-2 sm:grid-cols-3">
              <Input
                data-testid="task-spec-trial-value"
                value={trialValue}
                onChange={(event) => setTrialValue(event.target.value)}
                placeholder={t(language, "act.taught.trialValuePlaceholder", { field: activeField })}
              />
              <Input
                data-testid="task-spec-trial-evidence"
                value={trialEvidence}
                onChange={(event) => setTrialEvidence(event.target.value)}
                placeholder={t(language, "act.taught.trialEvidencePlaceholder", { field: activeField })}
              />
              <Input
                data-testid="task-spec-trial-expected"
                value={trialExpected}
                onChange={(event) => setTrialExpected(event.target.value)}
                placeholder={t(language, "act.taught.trialExpectedPlaceholder", { field: activeField })}
              />
            </div>
            <div className="flex flex-wrap gap-2">
              <Button
                size="sm"
                variant="outline"
                type="button"
                data-testid="task-spec-trial-submit"
                disabled={(!trialSource.trim() && kept.length === 0) || runTrial.isPending}
                onClick={() => runTrial.mutate()}
              >
                <Play className="mr-1 h-3.5 w-3.5" />
                {t(language, "act.taught.runTrial")}
              </Button>
              <Button size="sm" variant="outline" type="button" disabled={!trialSource.trim()} onClick={keepCase}>
                {t(language, "act.taught.keepCase")}
              </Button>
              <Button
                size="sm"
                type="button"
                data-testid="task-spec-activate-submit"
                disabled={activate.isPending}
                onClick={() => activate.mutate()}
              >
                <CheckCircle2 className="mr-1 h-3.5 w-3.5" />
                {t(language, "act.taught.activate")}
              </Button>
            </div>
          </div>
        </>
      ) : null}

      {lastCorrection ? <p className="break-words text-xs" data-testid="last-correction">{lastCorrection}</p> : null}
      {feedback ? (
        <p role="status" data-testid="task-spec-studio-feedback" className={feedback.ok ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
          {feedback.text}
        </p>
      ) : null}
    </div>
  );
}
