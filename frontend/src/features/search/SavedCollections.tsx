import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { collectionHref, collectionsApi, type SavedCollection } from "@/api/collections";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";
import { useCollections } from "./useCollections";

const SearchResults = React.lazy(() => import("./SearchResults").then((module) => ({ default: module.SearchResults })));

export function SavedCollections({ language, pinnedOnly = false, focusId }: { language: Language; pinnedOnly?: boolean; focusId?: string | null }) {
  const listing = useCollections(true);
  const collections = listing.data?.data.collections ?? [];
  const label = t(language, pinnedOnly ? "collections.pinned" : "collections.title");
  const qc = useQueryClient();
  const [selected, setSelected] = React.useState<string | null>(null);
  const [actionError, setActionError] = React.useState("");
  const open = useMutation({ mutationFn: (id: string) => collectionsApi.run(id) });
  const { mutate: run } = open;
  const change = useMutation({
    mutationFn: async ({ collection, remove }: { collection: SavedCollection; remove: boolean }) => remove
      ? collectionsApi.remove(collection.id)
      : collectionsApi.update(collection.id, { pinned: !collection.pinned }),
    onSuccess: (result, { collection, remove }) => {
      setActionError(result.ok ? "" : result.error ?? t(language, "ui.requestUnavailable"));
      if (!result.ok) return;
      if (remove && selected === collection.id) setSelected(null);
      void qc.invalidateQueries({ queryKey: ["collections"] });
    },
  });
  const acknowledge = useMutation({
    mutationFn: ({ id, run_id, revision }: { id: string; run_id: string; revision: number }) => collectionsApi.seen(id, { run_id, revision }),
  });
  const { reset: resetSeen } = acknowledge;
  React.useEffect(() => {
    if (focusId) {
      setSelected(focusId);
      resetSeen();
      run(focusId);
    }
  }, [focusId, resetSeen, run]);
  if (pinnedOnly) {
    const pins = collections.filter((collection) => collection.pinned);
    if (!pins.length) return null;
    return (
      <section className="space-y-1" aria-label={label}>
        <h2 className="text-sm font-medium">{label}</h2>
        <ul className="flex flex-wrap gap-2">
          {pins.map((collection) => <li key={collection.id}><a className="inline-block max-w-full break-words rounded-md border border-border px-3 py-2 text-sm" href={`#${collectionHref(collection.id)}`}>{collection.name}</a></li>)}
        </ul>
      </section>
    );
  }
  const active = collections.find((collection) => collection.id === selected);
  const result = open.data?.ok ? open.data.data : null;
  return (
    <section className="space-y-3 rounded-md border border-border p-3" aria-label={label}>
      <h2 className="font-medium">{label}</h2>
      <ul className="space-y-2">
        {collections.map((collection) => (
          <li key={collection.id} className="flex flex-wrap items-center gap-2">
            <Button variant={collection.id === selected ? "default" : "outline"} size="sm" disabled={open.isPending} onClick={() => {
              setSelected(collection.id);
              resetSeen();
              run(collection.id);
            }}>{collection.name}</Button>
            <Button variant="ghost" size="sm" disabled={change.isPending} onClick={() => change.mutate({ collection, remove: false })}>{t(language, collection.pinned ? "collections.unpin" : "collections.pin")}</Button>
            <Button variant="ghost" size="sm" disabled={change.isPending} onClick={() => change.mutate({ collection, remove: true })}>{t(language, "collections.delete")}</Button>
          </li>
        ))}
      </ul>
      {listing.data?.ok === false || open.data?.ok === false || actionError ? <p role="alert" className="text-sm">{actionError || listing.data?.error || open.data?.error || t(language, "ui.requestUnavailable")}</p> : null}
      {listing.data?.ok && !collections.length ? <p className="text-sm text-muted-foreground">{t(language, "collections.empty")}</p> : null}
      {open.isPending ? <p role="status" className="text-sm">{t(language, "ui.loading")}</p> : null}
      {active && result ? (
        <div className="space-y-2">
          <p role="status" className="text-sm">{t(language, "collections.new", { count: result.new_count })}</p>
          <Button variant="outline" size="sm" disabled={acknowledge.isPending || acknowledge.data?.ok} onClick={() => acknowledge.mutate({
            id: active.id, run_id: result.run_id, revision: result.revision,
          })}>{t(language, acknowledge.data?.ok ? "collections.seen" : "collections.markSeen")}</Button>
          {acknowledge.data?.ok === false ? <p role="alert" className="text-sm">{acknowledge.data.error || t(language, "ui.requestUnavailable")}</p> : null}
          <React.Suspense fallback={null}><SearchResults language={language} data={result} query={active.query} /></React.Suspense>
        </div>
      ) : null}
    </section>
  );
}
