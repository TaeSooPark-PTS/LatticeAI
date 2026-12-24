import * as React from "react";
import { devicesApi, type DeviceOverview, type DeviceSettings } from "@/api/devices";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { type Act, Field, Section } from "./parts";

export function Connection({ seen, act }: { seen: DeviceOverview; act: Act }) {
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const [draft, setDraft] = React.useState<Partial<DeviceSettings>>({});
  const { reach, settings, device } = seen;
  const put = (change: Partial<DeviceSettings>) => setDraft((old) => ({ ...old, ...change }));
  const { name, address, port, files_mb } = { ...settings, ...draft };
  const save = async (change: Partial<DeviceSettings>) => {
    if (await act(devicesApi.settings({ ...draft, ...change }))) setDraft({});
  };
  return (
    <Section title={t(language, "devices.connection")} hint={t(language, "devices.connectionHint")}>
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant={reach.state === "on" ? "success" : reach.state === "blocked" ? "warning" : "muted"}>{t(language, `devices.reach.${reach.state}`)}</Badge>
        {reach.address ? <code className="text-xs text-muted-foreground">{reach.address}</code> : null}
        <Button size="sm" variant={settings.enabled ? "outline" : "default"} onClick={() => void save({ enabled: !settings.enabled })}>
          {t(language, settings.enabled ? "devices.turnOff" : "devices.turnOn")}
        </Button>
        {reach.state === "on" ? <Button size="sm" variant="ghost" onClick={() => void act(devicesApi.sync())}>{t(language, "devices.syncNow")}</Button> : null}
      </div>
      {reach.state === "blocked" ? <p className="text-sm text-warning">{t(language, "devices.blockedHint")} <span className="text-xs">{reach.reason}</span></p> : null}
      {device ? <p className="text-xs text-muted-foreground">{t(language, "devices.ownKey", { key: device.fingerprint })} {t(language, `devices.keyStore.${seen.key_store}`)}</p> : null}
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); void save({}); }}>
        <Field label={t(language, "devices.ownName")}>{(id) => <Input id={id} value={name} maxLength={60} onChange={(event) => put({ name: event.target.value })} />}</Field>
        {mode === "basic" ? null : (
          <>
            <Field label={t(language, "devices.address")}>{(id) => <Input id={id} value={address} onChange={(event) => put({ address: event.target.value })} />}</Field>
            <Field label={t(language, "devices.port")}>{(id) => <Input id={id} type="number" min={0} max={65535} value={port} onChange={(event) => put({ port: Number(event.target.value) })} />}</Field>
            <Field label={t(language, "devices.filesLimit", { used: (seen.files_used / 1048576).toFixed(0) })}>{(id) => <Input id={id} type="number" min={0} value={files_mb} onChange={(event) => put({ files_mb: Number(event.target.value) })} />}</Field>
          </>
        )}
        <Button size="sm" type="submit" variant="outline">{t(language, "devices.save")}</Button>
      </form>
    </Section>
  );
}

export function Work({ seen, act }: { seen: DeviceOverview; act: Act }) {
  const language = useAppStore((state) => state.language);
  const { work, settings, devices } = seen;
  const millis = (micros: number) => (micros / 1000).toFixed(1);
  const toggle = (key: "ask_others" | "work_for_others") => (
    <label className="flex items-center gap-2 text-sm">
      <input type="checkbox" checked={settings[key]} onChange={(event) => void act(devicesApi.settings({ [key]: event.target.checked }))} /> {t(language, `devices.work.${key}`)}
    </label>
  );
  return (
    <Section title={t(language, "devices.work")} hint={t(language, "devices.workHint")}>
      {toggle("ask_others")}
      {toggle("work_for_others")}
      {work.here_micros === null ? null : <p className="text-xs text-muted-foreground">{t(language, "devices.work.here", { ms: millis(work.here_micros) })}</p>}
      {devices.map(({ id, name }) => {
        const micros = work.there_micros[id];
        return micros == null ? null : <p key={id} className="text-xs text-muted-foreground">{t(language, "devices.work.there", { name, ms: millis(micros) })}</p>;
      })}
      {work.done_elsewhere ? <p className="text-xs text-muted-foreground">{t(language, "devices.work.done", { count: work.done_elsewhere })}</p> : null}
    </Section>
  );
}
