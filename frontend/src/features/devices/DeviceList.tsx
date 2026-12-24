import * as React from "react";
import { deviceProblem, devicesApi, type PairedDevice, type RelayRoom, saveBlob } from "@/api/devices";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { type Act, AskFirst, Field, Section, when } from "./parts";

function Relay({ device, act }: { device: PairedDevice; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [text, setText] = React.useState("");
  const [room, setRoom] = React.useState<RelayRoom | null>(null);
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    const value = text.trim();
    const made = await act(value.startsWith("https://") ? devicesApi.makeRelay(device.id, value) : devicesApi.joinRelay(device.id, value));
    if (!made) return;
    setText("");
    setRoom(made.invite ? made : null);
  };
  return (
    <div className="flex basis-full flex-col gap-2 rounded-md border border-border p-3 text-sm">
      <p className="text-muted-foreground">{t(language, "devices.relayHint")}</p>
      {device.relay ? (
        <div className="flex flex-wrap items-center gap-2">
          <code className="text-xs">{device.relay}</code>
          <Button size="sm" variant="ghost" onClick={() => { setRoom(null); void act(devicesApi.dropRelay(device.id)); }}>{t(language, "devices.relayDrop")}</Button>
        </div>
      ) : null}
      <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => void save(event)}>
        <Field label={t(language, "devices.relayUrl")}>{(id) => <Input id={id} value={text} autoComplete="off" onChange={(event) => setText(event.target.value)} />}</Field>
        <Button size="sm" type="submit" variant="outline" disabled={!text.trim()}>{t(language, "devices.save")}</Button>
      </form>
      {room ? (
        <div className="flex flex-col gap-2 rounded-md border border-warning/40 p-3">
          <p>{t(language, "devices.relayOnce", { name: device.name })}</p>
          <code className="break-all text-xs">{room.invite}</code>
          <Button size="sm" variant="outline" className="self-start" onClick={() => saveBlob(new Blob([JSON.stringify(room.config)], { type: "application/json" }), "relay.json")}>{t(language, "devices.relayConfig")}</Button>
        </div>
      ) : null}
    </div>
  );
}

function Row({ device, act }: { device: PairedDevice; act: Act }) {
  const language = useAppStore((state) => state.language);
  const mode = useAppStore((state) => state.mode);
  const [relay, setRelay] = React.useState(false);
  const { last } = device;
  const state = device.revoked ? "revoked" : !last ? "new" : last.ok ? "ok" : "failed";
  return (
    <li className="flex flex-wrap items-center gap-2 rounded-md border border-border p-3">
      <div className="min-w-0 flex-1">
        <p className="font-medium">{device.name} <Badge variant={state === "ok" ? "success" : state === "failed" ? "warning" : "muted"}>{t(language, `devices.state.${state}`)}</Badge></p>
        <p className="text-xs text-muted-foreground"><code>{device.fingerprint}</code> {t(language, "devices.pairedAt", { when: when(device.paired_at, language) })}</p>
        {last && !device.revoked ? (
          <p className="text-xs text-muted-foreground">
            {t(language, last.relayed ? "devices.lastRelayed" : "devices.last", { when: when(last.at, language), sent: last.sent, received: last.received })} {deviceProblem(last.error)}
          </p>
        ) : null}
      </div>
      {device.revoked ? null : (
        <>
          {mode === "basic" ? null : <Button size="sm" variant="ghost" aria-expanded={relay} onClick={() => setRelay(!relay)}>{t(language, "devices.relay")}</Button>}
          <AskFirst label={t(language, "devices.revoke")} question={t(language, "devices.revokeAsk", { name: device.name })} onAgree={() => void act(devicesApi.revoke(device.id))} />
          {relay ? <Relay device={device} act={act} /> : null}
        </>
      )}
    </li>
  );
}

export function DeviceList({ devices, act }: { devices: PairedDevice[]; act: Act }) {
  const language = useAppStore((state) => state.language);
  return (
    <Section title={t(language, "devices.list")}>
      {devices.length ? <ul className="flex flex-col gap-2">{devices.map((device) => <Row key={device.id} device={device} act={act} />)}</ul>
        : <p className="text-sm text-muted-foreground">{t(language, "devices.none")}</p>}
    </Section>
  );
}
