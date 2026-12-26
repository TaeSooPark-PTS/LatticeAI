import type { StaleCopy } from "@/api/references";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import "@/i18n/references";
import { useAppStore } from "@/store/appStore";
import { useStaleCopies } from "./useStaleCopies";

const STATES = ["changed", "superseded", "missing"];

function grouped<K extends string>(copies: StaleCopy[], keyOf: (copy: StaleCopy) => K): StaleCopy[][] {
  const groups = new Map<K, StaleCopy[]>();
  for (const copy of copies) {
    const key = keyOf(copy);
    const group = groups.get(key);
    if (group) group.push(copy);
    else groups.set(key, [copy]);
  }
  return [...groups.values()];
}

export function StaleCopies() {
  const language = useAppStore((state) => state.language);
  const { found, failed, keep, forget } = useStaleCopies();
  if (!found?.references.length) return null;
  const documents = grouped(found.references, (copy) => JSON.stringify([copy.workspace, copy.derived_kind, copy.derived_id]));
  return (
    <Card data-testid="stale-copies">
      <CardHeader>
        <CardTitle>{t(language, "references.title")}</CardTitle>
        <CardDescription>{t(language, "references.hint")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {failed ? <p role="alert" className="text-sm text-destructive">{t(language, "references.failed")}</p> : null}
        <ul className="flex flex-col gap-4">
          {documents.map((places) => {
            const [one] = places as [StaleCopy, ...StaleCopy[]];
            const name = one.derived_title || one.derived_id;
            return (
              <li key={`${one.workspace}:${one.derived_kind}:${one.derived_id}`} className="flex flex-col gap-2 text-sm">
                <p className="break-words font-semibold">{name}</p>
                <p className="break-words text-xs text-muted-foreground">
                  {one.derived_kind === "canvas" ? t(language, "references.canvas") : one.derived_id}
                </p>
                <ul className="flex flex-col gap-2">
                  {grouped(places, (copy) => copy.source_id).map((copies) => {
                    const [copy] = copies as [StaleCopy, ...StaleCopy[]];
                    const source = copy.source_title ?? t(language, "references.unnamed");
                    return (
                      <li key={copy.source_id} className="flex flex-wrap items-center gap-2">
                        <span className="min-w-0 break-words">
                          {t(language, `references.${STATES.includes(copy.state) ? copy.state : "changed"}`, { source, count: copies.length })}
                        </span>
                        <Button size="sm" variant="outline" aria-label={t(language, "references.keepOne", { source, name })} onClick={() => void keep(copy)}>
                          {t(language, "references.keep")}
                        </Button>
                      </li>
                    );
                  })}
                </ul>
                {one.derived_kind === "file" ? (
                  <Button size="sm" variant="ghost" className="self-start" aria-label={t(language, "references.forgetOne", { name })} onClick={() => void forget(one)}>
                    {t(language, "references.forget")}
                  </Button>
                ) : null}
              </li>
            );
          })}
        </ul>
        {found.total > found.references.length ? (
          <p className="text-sm text-muted-foreground">{t(language, "references.more", { count: found.total - found.references.length })}</p>
        ) : null}
      </CardContent>
    </Card>
  );
}
