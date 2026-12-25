import { localMinute } from "@/lib/storedTime";
import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { collectionsApi } from "@/api/collections";
import { devicesApi, type DeviceOverview, type DevicePolicy, type DeviceShare, type PairedDevice, writePack } from "@/api/devices";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { type Act, AskFirst, DEVICES, Field, Section } from "./parts";

function Choice({ policy, label, onSave }: { policy: DevicePolicy; label: string; onSave: (policy: DevicePolicy) => void }) {
  const language = useAppStore((state) => state.language);
  const saved = useQuery({ queryKey: ["collections"], queryFn: collectionsApi.list });
  const [days, setDays] = React.useState(policy.days ? String(policy.days) : "");
  const [some, setSome] = React.useState(Boolean(policy.collections));
  const [chosen, setChosen] = React.useState(policy.collections ?? []);
  const collections = saved.data?.data.collections ?? [];
  const pick = (id: string, on: boolean) => setChosen((old) => (on ? [...old, id] : old.filter((one) => one !== id)));
  return (
    <form className="flex flex-col gap-3 rounded-md border border-border p-3 text-sm" onSubmit={(event) => { event.preventDefault(); onSave({ days: Number(days) || null, collections: some ? chosen : null }); }}>
      <p className="text-muted-foreground">{t(language, "devices.choiceHint")}</p>
      <label className="flex items-center gap-2"><input type="radio" checked={!some} onChange={() => setSome(false)} /> {t(language, "devices.choice.all")}</label>
      <label className="flex items-center gap-2"><input type="radio" checked={some} onChange={() => setSome(true)} /> {t(language, "devices.choice.some")}</label>
      {some ? (
        <fieldset className="flex flex-col gap-1 pl-6">
          <legend className="sr-only">{t(language, "devices.choice.some")}</legend>
          {collections.length ? collections.map(({ id, name }) => (
            <label key={id} className="flex items-center gap-2"><input type="checkbox" checked={chosen.includes(id)} onChange={(event) => pick(id, event.target.checked)} /> {name}</label>
          )) : <p className="text-muted-foreground">{t(language, "devices.choice.none")}</p>}
        </fieldset>
      ) : null}
      <Field label={t(language, "devices.choice.days")}>{(id) => <Input id={id} type="number" min={1} className="w-32" value={days} onChange={(event) => setDays(event.target.value)} />}</Field>
      <Button size="sm" type="submit" className="self-start">{label}</Button>
    </form>
  );
}

function Versions({ share, act }: { share: DeviceShare; act: Act }) {
  const language = useAppStore((state) => state.language);
  const found = useQuery({ queryKey: [...DEVICES, "conflicts", share.id], queryFn: () => devicesApi.conflicts(share.id) });
  return (
    <ul className="flex flex-col gap-3">
      {(found.data?.data.conflicts ?? []).map((conflict) => (
        <li key={conflict.document} className="flex flex-col gap-2 rounded-md border border-warning/40 p-3 text-sm">
          <p className="font-medium">{conflict.title ?? t(language, "devices.untitled")}</p>
          <div className="grid gap-2 md:grid-cols-2">
            {conflict.branches.map((branch) => (
              <div key={branch.branch} className="flex flex-col items-start gap-2 rounded border border-border p-2">
                <p className="text-xs text-muted-foreground">{localMinute(branch.changed_at)} {branch.shown ? t(language, "devices.version.shown") : null}</p>
                <p className="whitespace-pre-wrap break-words">{branch.deleted ? t(language, "devices.version.deleted") : <><strong>{branch.title}</strong> {branch.text}</>}</p>
                <Button size="sm" variant="outline" onClick={() => void act(devicesApi.keep(share.id, conflict.document, branch.branch))}>{t(language, "devices.version.keep")}</Button>
              </div>
            ))}
          </div>
        </li>
      ))}
    </ul>
  );
}

function Files({ share, act }: { share: DeviceShare; act: Act }) {
  const language = useAppStore((state) => state.language);
  const found = useQuery({ queryKey: [...DEVICES, "files", share.id], queryFn: () => devicesApi.files(share.id) });
  const files = found.data?.data.files ?? [];
  if (!files.length) return <p className="text-sm text-muted-foreground">{t(language, "devices.files.none")}</p>;
  return (
    <ul className="flex flex-col gap-1 text-sm">
      {files.map((file) => (
        <li key={file.node} className="flex items-center justify-between gap-2">
          <span className="min-w-0 truncate">{file.title ?? t(language, "devices.untitled")}</span>
          <Button size="sm" variant="ghost" onClick={() => void act(devicesApi.fetchFile(share.id, file.node))}>{t(language, "devices.files.fetch")}</Button>
        </li>
      ))}
    </ul>
  );
}

type Shown = "" | "choice" | "versions" | "files";

function Share({ share, names, act }: { share: DeviceShare; names: Map<string, string>; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [shown, setShown] = React.useState<Shown>("");
  const toggle = (what: Shown, label: string) => (
    <Button size="sm" variant="ghost" aria-expanded={shown === what} onClick={() => setShown(shown === what ? "" : what)}>{label}</Button>
  );
  const save = async (policy: DevicePolicy) => {
    if (await act(devicesApi.choose(share.id, policy))) setShown("");
  };
  return (
    <li className="flex flex-col gap-3 rounded-md border border-border p-3">
      <div className="text-sm">
        <p className="font-medium">{share.name} {share.conflicts ? <Badge variant="warning">{t(language, "devices.share.conflicts", { count: share.conflicts })}</Badge> : null}</p>
        <p className="text-xs text-muted-foreground">
          {t(language, "devices.share.state", { count: share.documents, names: share.members.map((id) => names.get(id)).join(", ") })} {share.waiting ? t(language, "devices.share.waiting", { count: share.waiting }) : null}
        </p>
      </div>
      <div className="flex flex-wrap gap-1">
        {toggle("choice", t(language, "devices.share.choose"))}
        {share.conflicts ? toggle("versions", t(language, "devices.share.compare")) : null}
        {toggle("files", t(language, "devices.files"))}
        <Button size="sm" variant="ghost" onClick={() => void act(writePack(share.id, share.name, false))}>{t(language, "devices.pack.changes")}</Button>
        <Button size="sm" variant="ghost" onClick={() => void act(writePack(share.id, share.name, true))}>{t(language, "devices.pack.everything")}</Button>
        <AskFirst label={t(language, "devices.share.stop")} question={t(language, "devices.share.stopAsk", { name: share.name })} onAgree={() => void act(devicesApi.leave(share.id))} />
      </div>
      {shown === "choice" ? <Choice policy={share.policy} label={t(language, "devices.save")} onSave={(policy) => void save(policy)} /> : null}
      {shown === "versions" ? <Versions share={share} act={act} /> : null}
      {shown === "files" ? <Files share={share} act={act} /> : null}
    </li>
  );
}

function Offer({ device, share, act }: { device: PairedDevice; share?: DeviceShare; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [open, setOpen] = React.useState(false);
  const label = t(language, "devices.share.with", { name: device.name });
  const start = async (policy: DevicePolicy) => {
    if (await act(devicesApi.share(device.id, "", policy))) setOpen(false);
  };
  return (
    <div className="flex flex-col gap-2">
      <Button size="sm" variant="outline" className="self-start" aria-expanded={open} onClick={() => setOpen(!open)}>{label}</Button>
      {open ? <Choice policy={share?.policy ?? {}} label={t(language, "devices.share.start")} onSave={(policy) => void start(policy)} /> : null}
    </div>
  );
}

function ReadPack({ act }: { act: Act }) {
  const language = useAppStore((state) => state.language);
  const [read, setRead] = React.useState<{ edits: number; changed: number } | null>(null);
  const choose = async (file?: File) => setRead(file ? await act(devicesApi.readPack(file)) : null);
  return (
    <Field label={t(language, "devices.pack.read")}>
      {(id) => (
        <>
          <input id={id} type="file" accept=".latticepack" className="text-sm" onChange={(event) => void choose(event.target.files?.[0])} />
          {read ? <p role="status" className="text-sm">{t(language, "devices.pack.done", read)}</p> : null}
        </>
      )}
    </Field>
  );
}

export function Shares({ seen, act }: { seen: DeviceOverview; act: Act }) {
  const language = useAppStore((state) => state.language);
  const names = new Map(seen.devices.map((device) => [device.id, device.name]));
  const [share] = seen.shares;
  const others = seen.devices.filter((device) => !device.revoked && !share?.members.includes(device.id));
  return (
    <Section title={t(language, "devices.shares")} hint={t(language, "devices.sharesHint")}>
      {seen.offers.map((offer) => (
        <div key={offer.id} className="flex flex-wrap items-center gap-2 rounded-md border border-primary/40 p-3 text-sm">
          <p className="flex-1">{t(language, "devices.offer", { name: offer.name, from: offer.from })}</p>
          <Button size="sm" onClick={() => void act(devicesApi.accept(offer.id))}>{t(language, "devices.offer.accept")}</Button>
          <Button size="sm" variant="ghost" onClick={() => void act(devicesApi.decline(offer.id))}>{t(language, "devices.offer.decline")}</Button>
        </div>
      ))}
      {seen.shares.length ? <ul className="flex flex-col gap-2">{seen.shares.map((one) => <Share key={one.id} share={one} names={names} act={act} />)}</ul>
        : <p className="text-sm text-muted-foreground">{t(language, "devices.shares.none")}</p>}
      {others.map((device) => <Offer key={device.id} device={device} share={share} act={act} />)}
      {share ? <ReadPack act={act} /> : null}
    </Section>
  );
}

export function Runs({ seen, act }: { seen: DeviceOverview; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [share] = seen.shares;
  const targets = share ? seen.devices.filter((device) => share.members.includes(device.id)) : [];
  const names = new Map(seen.devices.map((device) => [device.id, device.name]));
  if (!share || (!seen.runs.length && !seen.leaving.length)) return null;
  return (
    <Section title={t(language, "devices.runs")} hint={t(language, "devices.runsHint")}>
      {seen.runs.map((run) => (
        <div key={run.id} className="flex flex-wrap items-center gap-2 text-sm">
          <span className="min-w-0 flex-1 truncate">{run.name}</span>
          {targets.map((device) => <Button key={device.id} size="sm" variant="outline" onClick={() => void act(devicesApi.moveRun(share.id, run.id, device.id))}>{t(language, "devices.runs.move", { name: device.name })}</Button>)}
        </div>
      ))}
      {seen.leaving.map((run, at) => <p key={at} className="text-xs text-muted-foreground">{t(language, "devices.runs.leaving", { run: run.name, name: String(names.get(run.device)) })}</p>)}
    </Section>
  );
}
