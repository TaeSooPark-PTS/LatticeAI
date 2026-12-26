import { get } from "./base";

export type Formula = {
  id: string;
  title: string;
  law?: string;
  latex: string;
  source: string;
  symbols: string[];
  meanings: Array<{ symbol: string; meaning: string }>;
  notes: Array<{ kind: string }>;
};
export type FormulaMatch = Formula & { source_node: string; matched: { by: "symbol" | "meaning"; exact?: boolean } };
export type Clause = {
  id: string;
  title: string;
  law: string;
  level: string;
  citation: string;
  heading: string | null;
  text: string;
  citable: boolean;
  deleted: boolean;
};
export type ClauseChange = {
  change: "amended" | "added" | "removed" | "uncertain";
  citation: string;
  heading: string | null;
  before: string | null;
  after: string | null;
};
export type CellAddress = { sheet: string; cell: string };
export type Finding = { at: CellAddress; severity: "error" | "warning" | "info"; kind: string; formula?: string };
export type SheetAudit = {
  status: "audited" | "unread";
  reason?: string;
  formulas?: number;
  errors?: number;
  warnings?: number;
  infos?: number;
  macro_parts?: string[];
  findings?: Finding[];
  findings_total?: number;
  notes_total?: number;
};
type Named = { id: string; title: string };
export type DocumentParts = {
  document_id: string;
  title: string;
  sheet_audit: SheetAudit | null;
  revision: { unchanged: number; changes: ClauseChange[]; changes_total: number } | null;
  formulas: Formula[];
  clauses: Clause[];
  court_cases: Array<Named & { court?: string | null; decided?: string | null; disposition?: string | null }>;
  footnotes: Array<Named & { text: string }>;
  bibliography: Named[];
  totals: Record<"formulas" | "clauses" | "court_cases" | "footnotes" | "bibliography", number>;
};

export const EMPTY_PARTS: DocumentParts = {
  document_id: "",
  title: "",
  sheet_audit: null,
  revision: null,
  formulas: [],
  clauses: [],
  court_cases: [],
  footnotes: [],
  bibliography: [],
  totals: { formulas: 0, clauses: 0, court_cases: 0, footnotes: 0, bibliography: 0 },
};

export const getDocumentParts = (id: string) =>
  get<DocumentParts>("/knowledge-graph/document-parts", EMPTY_PARTS, { document_id: id });
export const findFormulas = (q: string) =>
  get("/knowledge-graph/formulas", { matches: [] as FormulaMatch[], total: 0, complete: true }, { q });
export const findClauses = (citation: string, law: string) =>
  get("/knowledge-graph/clauses", { citation, certain: false, clauses: [] as Clause[] }, { citation, law });
