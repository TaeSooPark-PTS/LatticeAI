import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { GitBranch, Plus, X } from "lucide-react";

import type { ApiResult } from "@/api/base";
import { branchesApi, type BranchInput, type BranchOutcome, type BranchView } from "@/api/decisions";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { BranchOutcomeView } from "./BranchOutcomeView";
import { Field, KnowledgePicker, Problem, problemOf, selectClass, useLanguage, type Picked } from "./parts";

const COLUMNS = {
  variables: ["name", "base", "changed"],
  formulas: ["name", "expression"],
  tasks: ["name", "days", "after"],
} as const;

type Kind = keyof typeof COLUMNS;
type Row = Record<string, string>;
type Draft = Record<Kind, Row[]> & { start: string; wrong: Picked[] };

const EMPTY: Draft = { variables: [{}], formulas: [], tasks: [], start: "", wrong: [] };

const filled = (rows: Row[]) => rows.filter((row) => Object.values(row).some((text) => text.trim()));
const cell = (row: Row, name: string) => row[name] ?? "";

function requestOf(draft: Draft): BranchInput["branch"] {
  return {
    variables: filled(draft.variables).map((row) => ({ name: cell(row, "name"), base: cell(row, "base"), changed: cell(row, "changed") })),
    formulas: filled(draft.formulas).map((row) => ({ name: cell(row, "name"), expression: cell(row, "expression") })),
    tasks: filled(draft.tasks).map((row) => ({
      name: cell(row, "name"),
      days: cell(row, "days"),
      after: cell(row, "after").split(",").map((name) => name.trim()).filter(Boolean),
    })),
    start: draft.start,
    assumed_false: draft.wrong.map((item) => item.node_id),
  };
}

function draftOf({ saved, outcome }: BranchView): Draft {
  const { variables, formulas, tasks, start } = saved.branch;
  return {
    variables: variables!.map(({ name, base, changed }) => ({ name, base, changed: changed! })),
    formulas: formulas!.map(({ name, expression }) => ({ name, expression })),
    tasks: tasks!.map(({ name, days, after }) => ({ name, days, after: after!.join(", ") })),
    start: start!,
    wrong: outcome.impact.assumed_false.map(({ node_id, title }) => ({ node_id, title })),
  };
}

function Rows({ kind, rows, onChange }: { kind: Kind; rows: Row[]; onChange: (rows: Row[]) => void }) {
  const language = useLanguage();
  const title = t(language, `decisions.branch.${kind}`);
  return (
    <fieldset className="flex flex-col gap-2">
      <legend className="pb-1 text-sm font-medium">{title}</legend>
      {rows.map((row, index) => (
        <div key={index} className="flex flex-wrap items-center gap-2">
          {COLUMNS[kind].map((column) => {
            const field = t(language, `decisions.branch.${column}`);
            return (
              <Input
                key={column}
                className="min-w-36 flex-1"
                aria-label={t(language, "decisions.branch.cell", { kind: title, index: index + 1, field })}
                placeholder={column === "name" ? field : `${field}: ${t(language, `decisions.branch.${column}Placeholder`)}`}
                value={cell(row, column)}
                onChange={(event) => onChange(rows.map((other, at) => (at === index ? { ...row, [column]: event.target.value } : other)))}
              />
            );
          })}
          <Button type="button" size="sm" variant="ghost" aria-label={t(language, "decisions.branch.remove", { kind: title, index: index + 1 })}
            onClick={() => onChange(rows.filter((_, at) => at !== index))}>
            <X className="h-4 w-4" />
          </Button>
        </div>
      ))}
      <Button type="button" size="sm" variant="outline" className="self-start" onClick={() => onChange([...rows, {}])}>
        <Plus className="h-3 w-3" /> {t(language, "decisions.branch.add", { kind: title })}
      </Button>
    </fieldset>
  );
}

export function BranchPanel() {
  const language = useLanguage();
  const client = useQueryClient();
  const [draft, setDraft] = React.useState<Draft>(EMPTY);
  const [title, setTitle] = React.useState("");
  const [parent, setParent] = React.useState<string | null>(null);
  const [outcome, setOutcome] = React.useState<BranchOutcome | null>(null);
  const [problem, setProblem] = React.useState("");
  const saved = useQuery({ queryKey: ["whatIfBranches"], queryFn: branchesApi.list });
  const change = (part: Partial<Draft>) => {
    setDraft({ ...draft, ...part });
    setOutcome(null);
  };
  const answered = <T,>(result: ApiResult<T | null>, use: (data: T) => void) => {
    setProblem(problemOf(result, t(language, "decisions.failed")));
    if (result.ok && result.data) use(result.data);
  };
  const run = useMutation({
    mutationFn: () => branchesApi.simulate({ branch: requestOf(draft) }),
    onSuccess: (result) => answered(result, setOutcome),
  });
  const save = useMutation({
    mutationFn: () => branchesApi.save({ title, parent_id: parent, branch: requestOf(draft) }),
    onSuccess: async (result) => {
      answered(result, (view) => {
        setOutcome(view.outcome);
        setParent(view.saved.scenario_id);
      });
      await client.invalidateQueries({ queryKey: ["whatIfBranches"] });
    },
  });
  const open = useMutation({
    mutationFn: (id: string) => branchesApi.load(id),
    onSuccess: (result) => answered(result, (view) => {
      setDraft(draftOf(view));
      setTitle(view.saved.title);
      setParent(view.saved.scenario_id);
      setOutcome(view.outcome);
    }),
  });
  const startOver = () => {
    setDraft(EMPTY);
    setTitle("");
    setParent(null);
    setOutcome(null);
    setProblem("");
  };
  const branches = saved.data?.data.branches ?? [];
  const busy = run.isPending || save.isPending || open.isPending;
  return (
    <Card data-testid="branch-panel">
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><GitBranch className="h-4 w-4" /> {t(language, "decisions.branch")}</CardTitle>
        <CardDescription>{t(language, "decisions.branch.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {branches.length > 0 ? (
          <Field label={t(language, "decisions.branch.saved")}>
            {(id) => (
              <select id={id} className={selectClass} value={parent ?? ""} disabled={busy}
                onChange={(event) => (event.target.value ? open.mutate(event.target.value) : startOver())}>
                <option value="">{t(language, "decisions.branch.new")}</option>
                {branches.map((branch) => <option key={branch.scenario_id} value={branch.scenario_id}>{branch.title}</option>)}
              </select>
            )}
          </Field>
        ) : null}
        <Rows kind="variables" rows={draft.variables} onChange={(variables) => change({ variables })} />
        <Rows kind="formulas" rows={draft.formulas} onChange={(formulas) => change({ formulas })} />
        <p className="text-xs text-muted-foreground">{t(language, "decisions.branch.formulaHint")}</p>
        <Rows kind="tasks" rows={draft.tasks} onChange={(tasks) => change({ tasks })} />
        {draft.tasks.length > 0 ? (
          <Field label={t(language, "decisions.branch.start")}>
            {(id) => (
              <Input id={id} value={draft.start} placeholder={t(language, "decisions.form.reviewPlaceholder")}
                onChange={(event) => change({ start: event.target.value })} />
            )}
          </Field>
        ) : null}
        <KnowledgePicker label={t(language, "decisions.branch.false")} value={draft.wrong} onChange={(wrong) => change({ wrong })} />
        <Problem text={problem} />
        <Button className="self-start" disabled={busy} onClick={() => run.mutate()}>{t(language, "decisions.branch.run")}</Button>
        {outcome ? <BranchOutcomeView outcome={outcome} /> : null}
        <div className="flex flex-wrap items-end gap-2">
          <Field label={t(language, "decisions.branch.title")}>
            {(id) => <Input id={id} value={title} onChange={(event) => setTitle(event.target.value)} />}
          </Field>
          <Button variant="outline" disabled={busy || !title.trim()} onClick={() => save.mutate()}>{t(language, "decisions.branch.save")}</Button>
        </div>
      </CardContent>
    </Card>
  );
}
