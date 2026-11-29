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
  const [confirmDeleteId, setConfirmDeleteId] = React.useState<string | null>(null);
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
      if (remove) setConfirmDeleteId(null);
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
  const unavailable = t(language, "ui.requestUnavailable");
  const alertMessage = actionError
    || (listing.data?.ok === false ? listing.data.error || unavailable : "")
    || (open.data?.ok === false ? open.data.error || unavailable : "")
    || (acknowledge.data?.ok === false ? acknowledge.data.error || unavailable : "");
  const statusMessage = open.isPending
    ? t(language, "ui.loading")
    : active && result
      ? t(language, "collections.new", { count: result.new_count })
      : "";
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
            {confirmDeleteId === collection.id ? (
              <>
                <Button variant="destructive" size="sm" disabled={change.isPending} onClick={() => change.mutate({ collection, remove: true })}>{t(language, "collections.confirmDelete")}</Button>
                <Button variant="ghost" size="sm" disabled={change.isPending} onClick={() => setConfirmDeleteId(null)}>{t(language, "collections.cancelDelete")}</Button>
              </>
            ) : (
              <Button variant="ghost" size="sm" disabled={change.isPending} onClick={() => setConfirmDeleteId(collection.id)}>{t(language, "collections.delete")}</Button>
            )}
          </li>
        ))}
      </ul>
      <p role="alert" className={alertMessage ? "text-sm" : "sr-only"}>{alertMessage}</p>
      {listing.data?.ok && !collections.length ? <p className="text-sm text-muted-foreground">{t(language, "collections.empty")}</p> : null}
      <p role="status" className={statusMessage ? "text-sm" : "sr-only"}>{statusMessage}</p>
      {active && result ? (
        <div className="space-y-2">
          <Button variant="outline" size="sm" disabled={acknowledge.isPending || acknowledge.data?.ok} onClick={() => acknowledge.mutate({
            id: active.id, run_id: result.run_id, revision: result.revision,
          })}>{t(language, acknowledge.data?.ok ? "collections.seen" : "collections.markSeen")}</Button>
          <React.Suspense fallback={null}><SearchResults language={language} data={result} query={active.query} /></React.Suspense>
        </div>
      ) : null}
    </section>
  );
}
