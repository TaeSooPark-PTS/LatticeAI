import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { vaultApi } from "@/api/vault";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/i18n";
import { ERASURES, Problem, Quiet, RecoveryCode, useActing, when } from "./parts";

export default function ErasePanel() {
  const { act, busy, language, problem } = useActing();
  const id = React.useId();
  const [chosen, setChosen] = React.useState("");
  const [typed, setTyped] = React.useState("");
  const [removeCopies, setRemoveCopies] = React.useState(false);
  const [code, setCode] = React.useState("");
  const overview = useQuery({ queryKey: ERASURES, queryFn: vaultApi.erasures });
  if (!overview.data) return <p role="status" className="text-sm text-muted-foreground">{t(language, "safe.loading")}</p>;
  if (!overview.data.ok) return <Problem text={t(language, "safe.failed", { error: overview.data.error ?? "" })} />;
  const { available, workspaces, erasures } = overview.data.data;
  const wanted = workspaces.find((workspace) => workspace.id === chosen);
  const name = wanted?.name || wanted?.id || "";
  const erase = async () => {
    const done = await act(() => vaultApi.erase({ workspace_id: chosen, remove_copies: removeCopies }));
    if (!done) return;
    setCode(done.recovery_code);
    setChosen("");
    setTyped("");
  };
  return (
    <div className="flex flex-col gap-4">
      <Quiet>{t(language, "safe.erase.about")}</Quiet>
      <Problem text={problem} />
      {code ? <RecoveryCode code={code} onKept={() => setCode("")} /> : null}
      {available ? null : <Quiet>{t(language, "safe.erase.unavailable")}</Quiet>}
      {available && !workspaces.length ? <Quiet>{t(language, "safe.erase.none")}</Quiet> : null}
      {available && workspaces.length ? (
        <form className="flex flex-col gap-3" onSubmit={(event) => { event.preventDefault(); void erase(); }}>
          <label htmlFor={`${id}-which`} className="text-sm">{t(language, "safe.erase.which")}</label>
          <select id={`${id}-which`} className="h-10 rounded-md border border-border bg-card px-3 text-sm" value={chosen} onChange={(event) => { setChosen(event.target.value); setTyped(""); }}>
            <option value="">{t(language, "safe.choose")}</option>
            {workspaces.map((workspace) => <option key={workspace.id} value={workspace.id}>{workspace.name || workspace.id}</option>)}
          </select>
          {wanted ? (
            <>
              <label className="flex items-start gap-2 text-sm">
                <input type="checkbox" className="mt-1" checked={removeCopies} onChange={() => setRemoveCopies(!removeCopies)} />
                {t(language, "safe.erase.copies")}
              </label>
              <Quiet>{t(language, "safe.erase.limits")}</Quiet>
              <label htmlFor={`${id}-typed`} className="text-sm">{t(language, "safe.erase.type", { name })}</label>
              <Input id={`${id}-typed`} autoComplete="off" value={typed} onChange={(event) => setTyped(event.target.value)} />
              <Button type="submit" variant="destructive" className="self-start" disabled={busy || typed.trim() !== name.trim()}>{t(language, "safe.erase.go")}</Button>
            </>
          ) : null}
        </form>
      ) : null}
      {erasures.length ? (
        <ul className="flex flex-col gap-3 border-t border-border pt-4 text-sm">
          {erasures.map((erasure) => (
            <li key={erasure.workspace_id}>
              <p className="font-medium break-all">{erasure.workspace_id}</p>
              <p className="text-muted-foreground">{when(language, erasure.asked_at)} · {t(language, `safe.erase.state.${erasure.state}`, { count: erasure.copies })}</p>
              <Problem text={erasure.problem && t(language, "safe.failed", { error: erasure.problem })} />
              {erasure.out_of_reach.length ? <p className="text-destructive">{t(language, "safe.erase.outOfReach", { places: erasure.out_of_reach.join(", ") })}</p> : null}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
