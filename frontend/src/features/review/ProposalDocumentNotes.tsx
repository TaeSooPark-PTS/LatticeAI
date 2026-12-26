import { Info } from "lucide-react";

import { t, type Language } from "@/i18n";

const TEXTS = {
  stale_preview: "proposals.notes.stalePreview",
  not_tracked: "proposals.notes.notTracked",
} as const;

function knownKinds(notes: unknown): (keyof typeof TEXTS)[] {
  if (!Array.isArray(notes)) return [];
  const kinds = notes.map((note) => (note as { kind?: unknown } | null)?.kind);
  return (Object.keys(TEXTS) as (keyof typeof TEXTS)[]).filter((kind) => kinds.includes(kind));
}

export function ProposalDocumentNotes({ language, notes }: { language: Language; notes: unknown }) {
  const kinds = knownKinds(notes);
  if (kinds.length === 0) return null;
  return (
    <ul className="space-y-1 text-xs text-muted-foreground" data-testid="proposal-document-notes">
      {kinds.map((kind) => (
        <li key={kind} className="flex items-start gap-1.5">
          <Info className="mt-0.5 h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{t(language, TEXTS[kind])}</span>
        </li>
      ))}
    </ul>
  );
}
