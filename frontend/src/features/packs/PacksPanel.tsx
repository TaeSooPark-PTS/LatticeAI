import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import {
  disablePack, enablePack, installPack, listPackKeys, listPacks, previewBundle, removePack, revokePackKey, rollbackPack, setPackHosts, trustPackKey,
  type Pack, type PackManifest, type Text,
} from "@/api/packs";
import { DataPanel } from "@/components/primitives";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/i18n";
import "@/i18n/packs";
import { useAppStore } from "@/store/appStore";
import { noteLabs } from "@/features/labs/labs";
import { Nearby } from "./Nearby";
import { PackRunner } from "./PackRunner";
import { PackScreen } from "./PackScreen";
import { SignIns } from "./SignIns";

const SpeechModels = React.lazy(() => import("@/features/voice/SpeechModels"));

type Act = (work: Promise<ApiResult<unknown>>) => Promise<boolean>;

export function rightsOf(manifest: PackManifest, language: "ko" | "en"): string[] {
  const { graph, documents, http, store, model, native, nearby } = manifest.capabilities;
  const list = (items: string[]) => ({ list: items.join(", ") });
  const rights = [
    graph && t(language, "packs.right.graph"),
    documents?.length && t(language, "packs.right.documents", list(documents)),
    http?.hosts?.length && t(language, "packs.right.http", list(http.hosts)),
    (http?.user_hosts || native?.streams?.length) && t(language, "packs.right.userHosts"),
    store && t(language, store.encrypted ? "packs.right.encrypted" : "packs.right.store", { size: String(store.max_mib) }),
    model && t(language, "packs.right.model"),
    native?.loopback && t(language, "packs.right.loopback"),
    native?.child_processes?.length && t(language, "packs.right.children", list(native.child_processes)),
    native?.gpu && t(language, "packs.right.gpu"),
    native?.inference?.length && t(language, "packs.right.inference", list(native.inference)),
    native?.streams?.length && t(language, "packs.right.streams", list(native.streams)),
    native?.devices?.length && t(language, "packs.right.devices", list(native.devices)),
    native?.apps?.length && t(language, "packs.right.apps", list(native.apps)),
    nearby && t(language, "packs.right.nearby"),
    ...(manifest.effects ?? []).map((effect) => t(language, effect.grade === "a4" ? "packs.right.effectAsk" : "packs.right.effect", { name: effect.title[language] })),
  ].filter((right): right is string => Boolean(right));
  return rights.length ? rights : [t(language, "packs.right.none")];
}

function Consent({ pack, act, onDone }: { pack: Pack; act: Act; onDone: () => void }) {
  const language = useAppStore((state) => state.language);
  const { manifest } = pack;
  return (
    <section aria-label={t(language, "packs.consent.title", { name: manifest.name[language] })} className="flex flex-col gap-3 rounded-md border border-warning/40 p-3 text-sm">
      <p className="font-medium">{t(language, "packs.consent.title", { name: manifest.name[language] })}</p>
      {manifest.labs ? <p className="text-warning">{t(language, "packs.labsAsk")}</p> : null}
      <ul className="list-disc pl-5">{rightsOf(manifest, language).map((right) => <li key={right}>{right}</li>)}</ul>
      <div className="flex gap-2">
        <Button size="sm" onClick={async () => { if (await act(enablePack(manifest.id, pack.rights))) onDone(); }}>{t(language, "packs.consent.agree")}</Button>
        <Button size="sm" variant="outline" onClick={onDone}>{t(language, "packs.cancel")}</Button>
      </div>
    </section>
  );
}

function Hosts({ pack, act }: { pack: Pack; act: Act }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const [text, setText] = React.useState(pack.hosts.join("\n"));
  return (
    <div className="flex flex-col gap-1.5">
      <label htmlFor={id} className="text-sm font-medium">{t(language, "packs.hosts")}</label>
      <p className="text-xs text-muted-foreground">{t(language, "packs.hostsHint")}</p>
      <Textarea id={id} value={text} className="min-h-16" onChange={(event) => setText(event.target.value)} />
      <Button size="sm" variant="outline" className="self-start" onClick={() => void act(setPackHosts(pack.manifest.id, text.split("\n").map((line) => line.trim()).filter(Boolean)))}>
        {t(language, "packs.save")}
      </Button>
    </div>
  );
}

function Removal({ pack, act, onDone }: { pack: Pack; act: Act; onDone: () => void }) {
  const language = useAppStore((state) => state.language);
  const [records, setRecords] = React.useState(false);
  return (
    <div role="group" className="flex flex-col gap-2 rounded-md border border-destructive/40 p-3 text-sm">
      <p>{t(language, "packs.removeAsk", { name: pack.manifest.name[language] })}</p>
      {pack.manifest.capabilities.store ? (
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={records} onChange={(event) => setRecords(event.target.checked)} /> {t(language, "packs.removeRecords")}
        </label>
      ) : null}
      <div className="flex gap-2">
        <Button size="sm" variant="destructive" onClick={async () => { if (await act(removePack(pack.manifest.id, records))) onDone(); }}>{t(language, "packs.remove")}</Button>
        <Button size="sm" variant="outline" onClick={onDone}>{t(language, "packs.cancel")}</Button>
      </div>
    </div>
  );
}

function PackCard({ pack, act }: { pack: Pack; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [shown, setShown] = React.useState<"" | "consent" | "run" | "remove">("");
  const { manifest } = pack;
  const ready = pack.enabled && pack.agreed && !pack.problem;
  const named = Boolean(manifest.capabilities.http?.user_hosts || manifest.capabilities.native?.streams?.length);
  const state = ready ? "on" : pack.enabled ? "ask" : "off";
  const toggle = (what: typeof shown) => setShown(shown === what ? "" : what);
  return (
    <li className="flex flex-col gap-3 rounded-md border border-border p-3">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          <h3 className="font-medium">{manifest.name[language as keyof Text]}</h3>
          <p className="text-sm text-muted-foreground">{manifest.description[language as keyof Text]}</p>
          <p className="mt-1 text-xs text-muted-foreground">{t(language, "packs.publisher", { publisher: pack.publisher, version: manifest.version })}</p>
          {pack.problem ? <p className="mt-1 text-xs text-destructive">{pack.problem}</p> : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {manifest.labs ? <Badge variant="warning">{t(language, "packs.labs")}</Badge> : null}
          {pack.installed ? <Badge variant={ready ? "success" : "muted"}>{t(language, `packs.state.${state}`)}</Badge> : null}
          {pack.installed ? null : (
            <Button size="sm" variant="outline" disabled={Boolean(pack.problem)} onClick={async () => { if (await act(installPack({ pack: manifest.id }))) setShown("consent"); }}>
              {t(language, "packs.install")}
            </Button>
          )}
          {pack.update ? <Button size="sm" variant="outline" onClick={() => void act(installPack({ pack: manifest.id }))}>{t(language, "packs.update", { version: pack.update })}</Button> : null}
          {pack.installed && !ready ? <Button size="sm" onClick={() => toggle("consent")}>{t(language, "packs.enable")}</Button> : null}
          {ready ? <Button size="sm" onClick={() => toggle("run")} aria-expanded={shown === "run"}>{t(language, shown === "run" ? "packs.close" : "packs.open")}</Button> : null}
          {pack.enabled ? <Button size="sm" variant="ghost" onClick={() => void act(disablePack(manifest.id))}>{t(language, "packs.disable")}</Button> : null}
          {pack.previous ? <Button size="sm" variant="ghost" onClick={() => void act(rollbackPack(manifest.id))}>{t(language, "packs.rollback")}</Button> : null}
          {pack.installed ? <Button size="sm" variant="ghost" onClick={() => toggle("remove")}>{t(language, "packs.remove")}</Button> : null}
        </div>
      </div>
      {shown === "consent" && pack.installed && !ready ? <Consent pack={pack} act={act} onDone={() => setShown("")} /> : null}
      {shown === "remove" && pack.installed ? <Removal pack={pack} act={act} onDone={() => setShown("")} /> : null}
      {shown === "run" && ready ? (
        <>
          {named ? <><Hosts pack={pack} act={act} /><SignIns pack={pack} /></> : null}
          {manifest.capabilities.native?.inference?.length ? <React.Suspense fallback={null}><SpeechModels tasks={manifest.capabilities.native.inference} /></React.Suspense> : null}
          {manifest.capabilities.nearby ? <Nearby pack={pack} /> : null}
          {pack.ui ? <PackScreen pack={pack} /> : null}
          <PackRunner pack={pack} />
        </>
      ) : null}
    </li>
  );
}

function OwnBundle({ act }: { act: Act }) {
  const language = useAppStore((state) => state.language);
  const id = React.useId();
  const [offer, setOffer] = React.useState<{ bundle: string; pack: Pack } | null>(null);
  const [error, setError] = React.useState("");
  const choose = async (file?: File) => {
    setOffer(null);
    setError("");
    if (!file) return;
    const seen = await previewBundle(file);
    if (seen.ok && seen.data.pack) setOffer({ bundle: seen.data.bundle, pack: seen.data.pack });
    else setError(seen.error ?? t(language, "packs.failed"));
  };
  return (
    <div className="flex flex-col gap-2">
      <label htmlFor={id} className="text-sm font-medium">{t(language, "packs.bundle")}</label>
      <p className="text-xs text-muted-foreground">{t(language, "packs.bundleHint")}</p>
      <input id={id} type="file" accept=".latticepack" className="text-sm" onChange={(event) => void choose(event.target.files?.[0])} />
      {error ? <p role="alert" className="text-sm text-destructive">{error}</p> : null}
      {offer ? (
        <div className="flex flex-col gap-2 rounded-md border border-border p-3 text-sm">
          <p className="font-medium">{offer.pack.manifest.name[language]} {t(language, "packs.publisher", { publisher: offer.pack.publisher, version: offer.pack.manifest.version })}</p>
          <ul className="list-disc pl-5">{rightsOf(offer.pack.manifest, language).map((right) => <li key={right}>{right}</li>)}</ul>
          <Button size="sm" className="self-start" onClick={async () => { if (await act(installPack({ bundle: offer.bundle }))) setOffer(null); }}>{t(language, "packs.install")}</Button>
        </div>
      ) : null}
    </div>
  );
}

function Publishers({ act }: { act: Act }) {
  const language = useAppStore((state) => state.language);
  const keys = useQuery({ queryKey: ["packs", "keys"], queryFn: listPackKeys });
  const [name, setName] = React.useState("");
  const [key, setKey] = React.useState("");
  const valid = name.trim() && /^[a-f0-9]{64}$/i.test(key.trim());
  return (
    <div className="flex flex-col gap-2">
      <h3 className="text-sm font-medium">{t(language, "packs.keys")}</h3>
      {(keys.data?.data.keys ?? []).map((known) => (
        <div key={known.public_key} className="flex items-center justify-between gap-2 text-sm">
          <span className="min-w-0 truncate">{known.publisher} <code className="text-xs text-muted-foreground">{known.public_key.slice(0, 16)}</code></span>
          <Button size="sm" variant="ghost" onClick={() => void act(revokePackKey(known.public_key))}>{t(language, "packs.keyRevoke", { name: known.publisher })}</Button>
        </div>
      ))}
      <div className="flex flex-wrap gap-2">
        <Input aria-label={t(language, "packs.keyName")} placeholder={t(language, "packs.keyName")} value={name} className="w-48" onChange={(event) => setName(event.target.value)} />
        <Input aria-label={t(language, "packs.keyValue")} placeholder={t(language, "packs.keyValue")} value={key} className="flex-1" onChange={(event) => setKey(event.target.value)} />
        <Button variant="outline" disabled={!valid} onClick={async () => {
          if (await act(trustPackKey({ public_key: key.trim().toLowerCase(), publisher: name.trim() }))) {
            setName("");
            setKey("");
          }
        }}>{t(language, "packs.keyAdd")}</Button>
      </div>
    </div>
  );
}

export default function PacksPanel() {
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const client = useQueryClient();
  const packs = useQuery({ queryKey: ["packs"], queryFn: listPacks });
  const listed = packs.data?.ok ? packs.data.data.packs : undefined;
  React.useEffect(() => { if (listed) noteLabs(listed); }, [listed]);
  const [query, setQuery] = React.useState("");
  const [error, setError] = React.useState("");
  const act: Act = async (work) => {
    const done = await work;
    setError(done.ok ? "" : done.error ?? t(language, "packs.failed"));
    await client.invalidateQueries({ queryKey: ["packs"] });
    return done.ok;
  };
  const wanted = query.trim().toLowerCase();
  const matches = ({ manifest }: Pack) =>
    !wanted || [manifest.id, ...Object.values(manifest.name), ...Object.values(manifest.description)].some((text) => text.toLowerCase().includes(wanted));
  return (
    <DataPanel title={t(language, "packs.title")} description={t(language, "packs.hint")} result={packs.data}>
      {(data) => {
        const found = data.packs.filter(matches).sort((one, other) => Number(other.installed) - Number(one.installed));
        return (
          <div className="flex flex-col gap-4">
            <Input type="search" aria-label={t(language, "packs.search")} placeholder={t(language, "packs.search")} value={query} onChange={(event) => setQuery(event.target.value)} />
            {error ? <p role="alert" className="text-sm text-destructive">{error}</p> : null}
            {found.length ? <ul className="flex flex-col gap-2">{found.map((pack) => <PackCard key={pack.manifest.id} pack={pack} act={act} />)}</ul>
              : <p className="text-sm text-muted-foreground">{t(language, "packs.none")}</p>}
            {mode === "basic" ? null : <><OwnBundle act={act} /><Publishers act={act} /></>}
          </div>
        );
      }}
    </DataPanel>
  );
}
