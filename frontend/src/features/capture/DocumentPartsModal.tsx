import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { X } from "lucide-react";
import "@/i18n/documentParts";
import { getDocumentParts, type ClauseChange, type DocumentParts, type SheetAudit } from "@/api/documentParts";
import { Badge } from "@/components/ui/badge";
import { useFocusTrap } from "@/lib/useFocusTrap";
import { t, type Language } from "@/i18n";

type Props = { language: Language; id: string; name: string; onClose: () => void };

function Section({ title, total, shown, language, children }: {
  title: string;
  total: number;
  shown: number;
  language: Language;
  children: React.ReactNode;
}) {
  return (
    <section className="space-y-2">
      <h3 className="text-sm font-semibold">{title} <span className="tabular-nums text-muted-foreground">{total}</span></h3>
      {children}
      {total > shown ? <p className="text-xs text-muted-foreground">{t(language, "parts.more", { shown, total })}</p> : null}
    </section>
  );
}

const listClass = "m-0 list-none divide-y divide-border rounded-md border border-border p-0 text-sm";

function Audit({ audit, language }: { audit: SheetAudit; language: Language }) {
  if (audit.status !== "audited") {
    return <p role="alert" className="text-sm">{t(language, "parts.audit.unread", { reason: audit.reason ?? "" })}</p>;
  }
  const findings = audit.findings ?? [];
  const total = audit.findings_total ?? 0;
  return (
    <Section title={t(language, "parts.audit")} total={total} shown={findings.length} language={language}>
      <p className="text-sm">
        {t(language, "parts.audit.counts", {
          formulas: audit.formulas ?? 0,
          errors: audit.errors ?? 0,
          warnings: audit.warnings ?? 0,
          infos: audit.infos ?? 0,
        })}
      </p>
      {audit.notes_total ? <p className="text-xs">{t(language, "parts.audit.gaps", { count: audit.notes_total })}</p> : null}
      {audit.macro_parts?.length ? <p className="text-xs">{t(language, "parts.audit.macros")}</p> : null}
      {findings.length ? (
        <ul className={listClass}>
          {findings.map((finding, index) => (
            <li key={index} className="flex flex-wrap items-center gap-2 p-2">
              <Badge variant={finding.severity === "error" ? "danger" : finding.severity === "warning" ? "warning" : "muted"}>
                {t(language, `parts.severity.${finding.severity}`)}
              </Badge>
              <span>{t(language, `parts.issue.${finding.kind}`)}</span>
              <code>{finding.at.sheet}!{finding.at.cell}</code>
              {finding.formula ? <code className="break-all text-xs text-muted-foreground">={finding.formula}</code> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </Section>
  );
}

function Change({ change, language }: { change: ClauseChange; language: Language }) {
  return (
    <li className="space-y-1 p-2">
      <p className="flex flex-wrap items-center gap-2">
        <strong>{change.citation}</strong>
        {change.heading ? <span>{change.heading}</span> : null}
        <Badge variant="muted">{t(language, `parts.change.${change.change}`)}</Badge>
      </p>
      {change.before ? <p className="text-xs"><span className="text-muted-foreground">{t(language, "parts.before")}</span> {change.before}</p> : null}
      {change.after ? <p className="text-xs"><span className="text-muted-foreground">{t(language, "parts.after")}</span> {change.after}</p> : null}
    </li>
  );
}

function Parts({ parts, language }: { parts: DocumentParts; language: Language }) {
  const { totals, revision, sheet_audit: audit } = parts;
  if (!audit && Object.values(totals).every((count) => !count)) {
    return <p className="text-sm text-muted-foreground">{t(language, "parts.none")}</p>;
  }
  return (
    <div className="space-y-5">
      {audit ? <Audit audit={audit} language={language} /> : null}
      {revision ? (
        <Section title={t(language, "parts.revision")} total={revision.changes_total} shown={revision.changes.length} language={language}>
          <p className="text-xs text-muted-foreground">{t(language, "parts.unchanged", { count: revision.unchanged })}</p>
          <ul className={listClass}>{revision.changes.map((change, index) => <Change key={index} change={change} language={language} />)}</ul>
        </Section>
      ) : null}
      {totals.clauses ? (
        <Section title={t(language, "parts.clauses")} total={totals.clauses} shown={parts.clauses.length} language={language}>
          <ul className={listClass}>
            {parts.clauses.map((clause) => (
              <li key={clause.id} className="space-y-1 p-2">
                <p className="flex flex-wrap items-center gap-2">
                  <strong>{clause.citation}</strong>
                  {clause.heading ? <span>{clause.heading}</span> : null}
                  {clause.citable ? null : <Badge variant="warning">{t(language, "parts.unsure")}</Badge>}
                </p>
                {clause.text ? <p className="text-xs">{clause.text}</p> : null}
              </li>
            ))}
          </ul>
        </Section>
      ) : null}
      {totals.formulas ? (
        <Section title={t(language, "parts.formulas")} total={totals.formulas} shown={parts.formulas.length} language={language}>
          <ul className={listClass}>
            {parts.formulas.map((formula) => (
              <li key={formula.id} className="space-y-1 p-2">
                <code className="break-all">{formula.latex || formula.source}</code>
                {formula.meanings.length ? (
                  <p className="text-xs text-muted-foreground">
                    {formula.meanings.map((entry) => `${entry.symbol}: ${entry.meaning}`).join(", ")}
                  </p>
                ) : null}
                {formula.notes.length ? <p className="text-xs">{t(language, "parts.formula.partial")}</p> : null}
              </li>
            ))}
          </ul>
        </Section>
      ) : null}
      {totals.court_cases ? (
        <Section title={t(language, "parts.cases")} total={totals.court_cases} shown={parts.court_cases.length} language={language}>
          <ul className={listClass}>
            {parts.court_cases.map((found) => (
              <li key={found.id} className="p-2">
                <strong>{found.title}</strong> {[found.court, found.decided].filter(Boolean).join(" ")}
              </li>
            ))}
          </ul>
        </Section>
      ) : null}
      {totals.footnotes ? (
        <Section title={t(language, "parts.footnotes")} total={totals.footnotes} shown={parts.footnotes.length} language={language}>
          <ul className={listClass}>{parts.footnotes.map((note) => <li key={note.id} className="p-2">{note.title} {note.text}</li>)}</ul>
        </Section>
      ) : null}
      {totals.bibliography ? (
        <Section title={t(language, "parts.bibliography")} total={totals.bibliography} shown={parts.bibliography.length} language={language}>
          <ul className={listClass}>{parts.bibliography.map((entry) => <li key={entry.id} className="p-2">{entry.title}</li>)}</ul>
        </Section>
      ) : null}
    </div>
  );
}

export default function DocumentPartsModal({ language, id, name, onClose }: Props) {
  const trap = useFocusTrap<HTMLDivElement>(onClose);
  const answer = useQuery({ queryKey: ["document-parts", id], queryFn: () => getDocumentParts(id) });
  return (
    <div
      className="file-preview-backdrop evidence-drawer-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={trap}
        className="file-preview-modal source-chunk-modal evidence-drawer"
        role="dialog"
        aria-modal="true"
        aria-label={t(language, "parts.aria", { name })}
      >
        <header className="file-preview-head">
          <strong className="file-preview-name">{name}</strong>
          <button type="button" className="file-preview-close" aria-label={t(language, "parts.close")} onClick={onClose}>
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </header>
        <div className="file-preview-body source-chunk-body">
          {!answer.data ? (
            <p role="status" className="file-preview-note">{t(language, "ui.loading")}</p>
          ) : answer.data.ok ? (
            <Parts parts={answer.data.data} language={language} />
          ) : (
            <p role="alert" className="file-preview-note is-error">{t(language, "parts.error", { reason: answer.data.error ?? "" })}</p>
          )}
        </div>
      </div>
    </div>
  );
}
