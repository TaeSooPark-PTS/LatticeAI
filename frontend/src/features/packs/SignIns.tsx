import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { forgetSignIn, keepSignIn, listSignIns, type Pack, type SignIn } from "@/api/packs";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";

const EMPTY = { name: "", user: "", header: "", secret: "", addresses: "" };

function Kept({ pack }: { pack: Pack }) {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const id = React.useId();
  const queryKey = ["packs", "sign-ins", pack.manifest.id];
  const kept = useQuery({ queryKey, queryFn: () => listSignIns(pack.manifest.id) });
  const [kind, setKind] = React.useState<SignIn["kind"]>("password");
  const [draft, setDraft] = React.useState(EMPTY);
  const [error, setError] = React.useState("");
  const act = async (work: ReturnType<typeof keepSignIn>) => {
    const done = await work;
    setError(done.ok ? "" : done.error ?? t(language, "packs.failed"));
    await client.invalidateQueries({ queryKey });
    return done.ok;
  };
  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    const extra = kind === "password" ? { user: draft.user } : { header: draft.header };
    const addresses = draft.addresses.split("\n").map((line) => line.trim()).filter(Boolean);
    if (await act(keepSignIn(pack.manifest.id, { name: draft.name, kind, ...extra, secret: draft.secret, addresses }))) setDraft(EMPTY);
  };
  const field = (name: keyof typeof EMPTY, label: string, type = "text") => (
    <label className="flex flex-col gap-1 text-xs">
      {label}
      <Input type={type} value={draft[name]} autoComplete={type === "password" ? "new-password" : "off"} onChange={(event) => setDraft({ ...draft, [name]: event.target.value })} />
    </label>
  );
  const known = kept.data?.data;
  return (
    <div className="flex flex-col gap-2 text-sm">
      <p className="text-xs text-muted-foreground">
        {t(language, "packs.signIns.hint")} {known ? t(language, known.kept_in === "keychain" ? "packs.signIns.keychain" : "packs.signIns.file") : null}
      </p>
      <ul className="flex flex-col gap-1">
        {known?.sign_ins.map((one) => (
          <li key={one.name} className="flex items-center justify-between gap-2">
            <span className="min-w-0 truncate">{one.name} <span className="text-xs text-muted-foreground">{one.addresses.join(", ")}</span></span>
            <Button size="sm" variant="ghost" onClick={() => void act(forgetSignIn(pack.manifest.id, one.name))}>{t(language, "packs.signIns.forget", { name: one.name })}</Button>
          </li>
        ))}
      </ul>
      <form className="flex flex-col gap-2" onSubmit={(event) => void save(event)}>
        <label htmlFor={`${id}-kind`} className="text-xs">{t(language, "packs.signIns.kind")}</label>
        <select id={`${id}-kind`} value={kind} className="rounded-md border border-border bg-background p-2" onChange={(event) => setKind(event.target.value as SignIn["kind"])}>
          <option value="password">{t(language, "packs.signIns.password")}</option>
          <option value="key">{t(language, "packs.signIns.key")}</option>
        </select>
        {field("name", t(language, "packs.signIns.name"))}
        {kind === "password" ? field("user", t(language, "packs.signIns.user")) : field("header", t(language, "packs.signIns.header"))}
        {field("secret", t(language, `packs.signIns.secret.${kind}`), "password")}
        <label className="flex flex-col gap-1 text-xs">
          {t(language, `packs.signIns.addresses.${kind}`)}
          <Textarea value={draft.addresses} className="min-h-12" onChange={(event) => setDraft({ ...draft, addresses: event.target.value })} />
        </label>
        {error ? <p role="alert" className="text-destructive">{error}</p> : null}
        <Button type="submit" size="sm" variant="outline" className="self-start" disabled={!draft.name.trim() || !draft.secret || !draft.addresses.trim()}>{t(language, "packs.signIns.save")}</Button>
      </form>
    </div>
  );
}

export function SignIns({ pack }: { pack: Pack }) {
  const language = useAppStore((state) => state.language);
  const [open, setOpen] = React.useState(false);
  return (
    <div className="flex flex-col gap-2">
      <Button size="sm" variant="ghost" className="self-start" aria-expanded={open} onClick={() => setOpen(!open)}>{t(language, "packs.signIns")}</Button>
      {open ? <Kept pack={pack} /> : null}
    </div>
  );
}
