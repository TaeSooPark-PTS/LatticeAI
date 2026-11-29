import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { collectionsApi, type CollectionFilters } from "@/api/collections";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";

export function SaveSearchButton({ language, query, filters }: { language: Language; query: string; filters: CollectionFilters }) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(query.slice(0, 80));
  const [pinned, setPinned] = useState(false);
  const qc = useQueryClient();
  const save = useMutation({
    mutationFn: () => collectionsApi.create({ name: name.trim(), query, filters, pinned }),
    onSuccess: (result) => {
      if (result.ok) void qc.invalidateQueries({ queryKey: ["collections"] });
    },
  });
  if (save.data?.ok) return <p role="status" className="text-sm">{t(language, "collections.saved")}</p>;
  if (!editing) return <Button variant="outline" size="sm" onClick={() => setEditing(true)}>{t(language, "collections.saveSearch")}</Button>;
  return (
    <form className="flex flex-wrap items-center gap-2" onSubmit={(event) => {
      event.preventDefault();
      if (name.trim() && !save.isPending) save.mutate();
    }}>
      <Input className="max-w-64" aria-label={t(language, "collections.name")} value={name} onChange={(event) => setName(event.target.value)} />
      <label className="flex items-center gap-2 text-sm">
        <input type="checkbox" checked={pinned} onChange={(event) => setPinned(event.target.checked)} />
        {t(language, "collections.pin")}
      </label>
      <Button type="submit" size="sm" disabled={!name.trim() || save.isPending}>{t(language, "collections.save")}</Button>
      {save.data && !save.data.ok ? <p role="alert" className="w-full text-sm">{save.data.error ?? t(language, "ui.requestUnavailable")}</p> : null}
    </form>
  );
}
