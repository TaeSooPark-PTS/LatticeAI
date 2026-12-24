import * as React from "react";
import type { SegmentRef, SegmentView } from "@/api/canvas";
import { t, type Language } from "@/i18n";

const SHOWN = 24;

export function PassagePicker({ documentId, language, load, place }: {
  documentId: string;
  language: Language;
  load: (documentId: string) => Promise<SegmentView[]>;
  place: (ref: SegmentRef) => void;
}) {
  const [passages, setPassages] = React.useState<SegmentView[] | "closed" | "loading" | "failed">("closed");
  const [needle, setNeedle] = React.useState("");
  const alive = React.useRef(true);
  React.useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);
  const open = async () => {
    setPassages("loading");
    const found = await load(documentId).catch(() => "failed" as const);
    if (alive.current) setPassages(found);
  };
  if (!Array.isArray(passages)) {
    return (
      <div className="studio-row">
        <button type="button" disabled={passages === "loading"} onClick={() => void open()}>{t(language, "canvas.passages.open")}</button>
        {passages === "failed" ? <span role="alert">{t(language, "canvas.passages.failed")}</span> : null}
      </div>
    );
  }
  if (!passages.length) return <p>{t(language, "canvas.passages.none")}</p>;
  const wanted = needle.trim().toLowerCase();
  const found = passages.filter((passage) => `${passage.title} ${passage.excerpt}`.toLowerCase().includes(wanted));
  return (
    <section aria-label={t(language, "canvas.passages.title")}>
      <input
        type="search"
        value={needle}
        placeholder={t(language, "canvas.passages.search")}
        aria-label={t(language, "canvas.passages.search")}
        onChange={(event) => setNeedle(event.target.value)}
      />
      <p>{t(language, "canvas.passages.count", { shown: Math.min(found.length, SHOWN), count: found.length })}</p>
      <ul className="canvas-passages">
        {found.slice(0, SHOWN).map((passage) => (
          <li key={passage.ref.segment_id}>
            <button type="button" onClick={() => place(passage.ref)}>{passage.excerpt || passage.title}</button>
          </li>
        ))}
      </ul>
    </section>
  );
}
