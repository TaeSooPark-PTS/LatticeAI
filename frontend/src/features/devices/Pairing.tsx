import * as React from "react";
import { devicesApi, type DevicePairing } from "@/api/devices";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";
import { type Act, Field, Section } from "./parts";

function Code({ pairing }: { pairing: DevicePairing }) {
  const language = useAppStore((state) => state.language);
  return (
    <div className="flex flex-wrap items-start gap-4">
      {pairing.qr ? (
        <svg role="img" aria-label={t(language, "devices.pair.qr")} viewBox={`-4 -4 ${pairing.qr.size + 8} ${pairing.qr.size + 8}`} className="h-44 w-44 rounded bg-white" shapeRendering="crispEdges">
          <path d={pairing.qr.path} fill="#000" />
        </svg>
      ) : null}
      <div className="flex min-w-0 flex-1 flex-col gap-2">
        <p className="text-sm">{t(language, "devices.pair.showHint", { seconds: String(pairing.seconds) })}</p>
        <Field label={t(language, "devices.pair.code")}>
          {(id) => <textarea id={id} readOnly rows={4} value={pairing.code} className="w-full break-all rounded-md border border-border bg-transparent p-2 font-mono text-xs" onFocus={(event) => event.target.select()} />}
        </Field>
      </div>
    </div>
  );
}

function Compare({ pairing, act }: { pairing: DevicePairing; act: Act }) {
  const language = useAppStore((state) => state.language);
  const digits = String(pairing.digits);
  return (
    <div className="flex flex-col items-start gap-3 rounded-md border border-warning/40 p-4">
      <p className="text-sm">{t(language, "devices.pair.compare", { name: String(pairing.name) })}</p>
      <output aria-label={t(language, "devices.pair.digits")} className="font-mono text-3xl tracking-[0.3em]">{digits}</output>
      {pairing.stage === "waiting" ? <p role="status" className="text-sm text-muted-foreground">{t(language, "devices.pair.waiting")}</p> : (
        <div className="flex gap-2">
          <Button size="sm" onClick={() => void act(devicesApi.confirm(digits))}>{t(language, "devices.pair.same")}</Button>
          <Button size="sm" variant="destructive" onClick={() => void act(devicesApi.endPairing())}>{t(language, "devices.pair.different")}</Button>
        </div>
      )}
    </div>
  );
}

export function Pairing({ pairing, act }: { pairing: DevicePairing; act: Act }) {
  const language = useAppStore((state) => state.language);
  const [code, setCode] = React.useState("");
  const { stage } = pairing;
  const isOpen = stage === "code" || stage === "compare" || stage === "waiting";
  const join = async (event: React.FormEvent) => {
    event.preventDefault();
    if (await act(devicesApi.enterCode(code.trim()))) setCode("");
  };
  return (
    <Section title={t(language, "devices.pair")} hint={t(language, "devices.pairHint")}>
      {stage === "code" ? <Code pairing={pairing} /> : null}
      {stage === "compare" || stage === "waiting" ? <Compare pairing={pairing} act={act} /> : null}
      {stage === "paired" ? <p role="status" className="text-sm text-success">{t(language, "devices.pair.done", { name: String(pairing.name) })}</p> : null}
      {stage === "failed" ? <p role="alert" className="text-sm text-destructive">{t(language, `devices.pair.failed.${pairing.reason}`)}</p> : null}
      {isOpen ? <Button size="sm" variant="outline" className="self-start" onClick={() => void act(devicesApi.endPairing())}>{t(language, "devices.cancel")}</Button> : (
        <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => void join(event)}>
          <Button type="button" size="sm" onClick={() => void act(devicesApi.showCode())}>{t(language, "devices.pair.show")}</Button>
          <Field label={t(language, "devices.pair.enter")}>{(id) => <Input id={id} value={code} autoComplete="off" onChange={(event) => setCode(event.target.value)} />}</Field>
          <Button type="submit" size="sm" variant="outline" disabled={!code.trim()}>{t(language, "devices.pair.join")}</Button>
        </form>
      )}
    </Section>
  );
}
