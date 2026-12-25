import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { keyPlace, registerKey, vaultApi, type VaultOverview } from "@/api/vault";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { type Acting, Confirm, KEYS, LOCK, Part, Problem, Quiet, RecoveryCode, useActing, when } from "./parts";

const KEYSTORES = ["secure_enclave", "tpm", "system_keystore", "software"];
const REGISTRATION_OVER = 410;

function Keys({ acting }: { acting: Acting }) {
  const { act, busy, language, setProblem } = acting;
  const id = React.useId();
  const [label, setLabel] = React.useState("");
  const [code, setCode] = React.useState("");
  const registered = useQuery({ queryKey: KEYS, queryFn: vaultApi.keys });
  const place = useQuery({ queryKey: ["safe-key-place"], queryFn: keyPlace, staleTime: Infinity });
  const { passkeys, signs_risky } = registered.data?.data ?? { passkeys: [], signs_risky: false };
  const add = async () => {
    const name = label.trim();
    const isDone = await act(async () => {
      const done = await registerKey(name);
      if (!done) return { ok: false as const, status: 0, source: "unavailable" as const, data: null, error: t(language, "safe.keys.cancelled") };
      return done.status === REGISTRATION_OVER ? { ...done, error: t(language, "safe.keys.late") } : done;
    });
    if (isDone) setLabel("");
  };
  const where = place.data;
  return (
    <Part title={t(language, "safe.keys")}>
      <Quiet>{t(language, "safe.keys.about")}</Quiet>
      <Problem text={registered.data && !registered.data.ok ? registered.data.error : null} />
      <ul className="flex flex-col gap-2">
        {passkeys.map((key) => (
          <li key={key.id} className="flex flex-wrap items-start justify-between gap-3 text-sm">
            <div>
              <p className="font-medium">{key.label}</p>
              <p className="text-xs text-muted-foreground">{[when(language, key.added_at), key.site, t(language, key.opens_folder ? "safe.keys.opens" : "safe.keys.signsOnly")].join(" · ")}</p>
            </div>
            <Confirm label={t(language, "safe.keys.remove")} name={t(language, "safe.keys.remove.name", { name: key.label })} warning={t(language, "safe.keys.remove.warning")} go={t(language, "safe.keys.remove")} busy={busy} onGo={() => act(() => vaultApi.removeKey(key.id))} />
          </li>
        ))}
      </ul>
      {where === "here" ? (
        <form className="flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); setProblem(""); void add(); }}>
          <div className="flex flex-col gap-1">
            <label htmlFor={`${id}-label`} className="text-sm">{t(language, "safe.keys.label")}</label>
            <Input id={`${id}-label`} maxLength={80} value={label} onChange={(event) => setLabel(event.target.value)} />
          </div>
          <Button type="submit" variant="outline" disabled={busy || !label.trim()}>{t(language, "safe.keys.add")}</Button>
        </form>
      ) : null}
      {where === "unsupported" ? <Quiet>{t(language, "safe.keys.unsupported")}</Quiet> : null}
      {typeof where === "object" ? <Quiet>{t(language, "safe.keys.elsewhere")} <a className="underline" href={where.link} target="_blank" rel="noreferrer">{where.link}</a></Quiet> : null}
      <label className="flex items-start gap-2 text-sm">
        <input type="checkbox" className="mt-1" checked={signs_risky} disabled={busy || (!signs_risky && !passkeys.length)} onChange={() => void act(() => vaultApi.signing(!signs_risky))} />
        <span>{t(language, "safe.signing")}<span className="block text-xs text-muted-foreground">{t(language, "safe.signing.about")}</span></span>
      </label>
      {signs_risky ? (
        <details className="text-sm">
          <summary>{t(language, "safe.signing.lost")}</summary>
          <form className="mt-2 flex flex-wrap items-end gap-2" onSubmit={(event) => { event.preventDefault(); void act(() => vaultApi.signing(false, code)).then(() => setCode("")); }}>
            <div className="flex flex-col gap-1">
              <label htmlFor={`${id}-code`}>{t(language, "safe.code")}</label>
              <Input id={`${id}-code`} autoComplete="off" spellCheck={false} value={code} onChange={(event) => setCode(event.target.value)} />
            </div>
            <Button type="submit" variant="outline" disabled={busy || !code.trim()}>{t(language, "safe.signing.off")}</Button>
          </form>
        </details>
      ) : null}
    </Part>
  );
}

function State({ seen, acting }: { seen: VaultOverview; acting: Acting }) {
  const { language } = acting;
  const count = seen.waiting.databases + seen.waiting.files;
  const keystore = seen.keystore && KEYSTORES.includes(seen.keystore) ? seen.keystore : "none";
  return (
    <div className="flex flex-col gap-2">
      <p role="status" className="font-medium">{t(language, seen.pending ? `safe.lock.pending.${seen.pending}` : seen.protected ? "safe.lock.on" : "safe.lock.off")}</p>
      {seen.pending ? <Quiet>{t(language, "safe.restart")}{count && seen.pending === "protect" ? ` ${t(language, "safe.lock.waiting", { count })}` : ""}</Quiet> : null}
      {seen.protected ? <Quiet>{t(language, `safe.keystore.${keystore}`)}</Quiet> : null}
      <Problem text={seen.problem && t(language, "safe.lock.problem", { error: seen.problem })} />
    </div>
  );
}

export default function LockPanel() {
  const acting = useActing();
  const { act, busy, language, problem } = acting;
  const [code, setCode] = React.useState("");
  const overview = useQuery({ queryKey: LOCK, queryFn: vaultApi.overview });
  if (!overview.data) return <p role="status" className="text-sm text-muted-foreground">{t(language, "safe.loading")}</p>;
  if (!overview.data.ok) return <Problem text={t(language, "safe.failed", { error: overview.data.error ?? "" })} />;
  const seen = overview.data.data;
  const protect = async () => setCode((await act(vaultApi.protect))?.recovery_code ?? "");
  const renew = async () => setCode((await act(vaultApi.newCode))?.recovery_code ?? "");
  return (
    <div className="flex flex-col gap-4">
      <State seen={seen} acting={acting} />
      <Problem text={problem} />
      {code ? <RecoveryCode code={code} onKept={() => setCode("")} /> : null}
      {seen.protected && seen.pending !== "remove" ? (
        <div className="flex flex-col items-start gap-2">
          <Confirm label={t(language, "safe.code.new")} warning={t(language, "safe.code.new.warning")} go={t(language, "safe.code.new")} busy={busy} onGo={renew} />
          {seen.pending === "change_key" ? null : (
            <>
              <Confirm label={t(language, "safe.lock.changeKey")} warning={t(language, "safe.lock.changeKey.warning")} go={t(language, "safe.lock.changeKey")} busy={busy} onGo={() => act(vaultApi.changeKey)} />
              <Confirm label={t(language, "safe.lock.remove")} warning={t(language, "safe.lock.remove.warning")} go={t(language, "safe.lock.remove")} busy={busy} onGo={() => act(vaultApi.remove)} />
            </>
          )}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          <Quiet>{t(language, "safe.lock.about")}</Quiet>
          <Button className="self-start" disabled={busy} onClick={() => void protect()}>{t(language, seen.pending ? "safe.lock.keep" : "safe.lock.protect")}</Button>
        </div>
      )}
      {seen.not_covered.length ? (
        <details className="text-sm">
          <summary>{t(language, "safe.uncovered")}</summary>
          <ul className="mt-2 list-disc pl-5 text-muted-foreground">
            {seen.not_covered.map((name) => <li key={name}>{t(language, `safe.uncovered.${name}`)}</li>)}
          </ul>
        </details>
      ) : null}
      {seen.protected ? <Keys acting={acting} /> : null}
    </div>
  );
}
