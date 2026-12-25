import * as React from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { ApiResult } from "@/api/base";
import { formatBytesCompact } from "@/api/actionable";
import {
  closeNearby, linkNearby, openNearby, removeNearbyBox, seeNearby, seeNearbyAuthority,
  type NearbyLink, type Pack, type Qr,
} from "@/api/packs";
import { Button } from "@/components/ui/button";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";

const LOOK_MS = 5000;
const LENGTHS = [15, 30, 60, 120];
const queryKey = ["packs", "nearby"];

export type NearbyItem = { box: string; item: string };

const same = (one: NearbyItem, other: NearbyItem) => one.box === other.box && one.item === other.item;
const useNearby = (enabled = true) => useQuery({ queryKey, queryFn: seeNearby, refetchInterval: LOOK_MS, enabled });

function Code({ url, qr }: { url: string; qr: Qr }) {
  return (
    <div className="flex flex-col gap-2">
      {qr ? (
        <svg role="img" aria-label={url} viewBox={`-4 -4 ${qr.size + 8} ${qr.size + 8}`} className="h-56 w-56 self-start rounded-md bg-white" shapeRendering="crispEdges">
          <path d={qr.path} fill="black" />
        </svg>
      ) : null}
      <code className="select-all break-all text-xs text-muted-foreground">{url}</code>
    </div>
  );
}

function Trust() {
  const language = useAppStore((state) => state.language);
  const authority = useQuery({ queryKey: [...queryKey, "authority"], queryFn: seeNearbyAuthority });
  const known = authority.data?.data;
  if (!known?.page) return null;
  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs text-muted-foreground">{t(language, "packs.nearby.trustHint", { name: known.name })}</p>
      <Code {...known.page} />
      <p className="text-xs">{t(language, "packs.nearby.fingerprint")} <code className="select-all break-all">{known.fingerprint}</code></p>
    </div>
  );
}

export function Nearby({ pack }: { pack: Pack }) {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const id = React.useId();
  const nearby = useNearby();
  const [minutes, setMinutes] = React.useState(30);
  const [trust, setTrust] = React.useState(false);
  const [error, setError] = React.useState("");
  const act = async (work: Promise<ApiResult<unknown>>) => {
    const done = await work;
    setError(done.ok ? "" : done.error ?? t(language, "packs.failed"));
    await client.invalidateQueries({ queryKey });
  };
  const own = pack.manifest.id;
  const on = nearby.data?.data.on?.pack === own ? nearby.data.data.on : null;
  const boxes = (nearby.data?.data.boxes ?? []).filter((box) => box.pack === own);
  return (
    <section aria-labelledby={`${id}-title`} className="flex flex-col gap-2 rounded-md border border-border p-3 text-sm">
      <h4 id={`${id}-title`} className="font-medium">{t(language, "packs.nearby")}</h4>
      <p className="text-xs text-muted-foreground">{t(language, "packs.nearby.hint")}</p>
      {on ? (
        <>
          <p role="status">{t(language, "packs.nearby.open", { origin: on.origin, count: String(Math.ceil(on.seconds / 60)) })}</p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" onClick={() => void act(closeNearby())}>{t(language, "packs.nearby.off")}</Button>
            <Button size="sm" variant="ghost" aria-expanded={trust} onClick={() => setTrust(!trust)}>{t(language, "packs.nearby.trust")}</Button>
          </div>
          {trust ? <Trust /> : null}
        </>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <label htmlFor={`${id}-minutes`} className="text-xs">{t(language, "packs.nearby.minutes")}</label>
          <select id={`${id}-minutes`} value={minutes} className="rounded-md border border-border bg-background p-2" onChange={(event) => setMinutes(Number(event.target.value))}>
            {LENGTHS.map((length) => <option key={length} value={length}>{t(language, "packs.nearby.minute", { count: String(length) })}</option>)}
          </select>
          <Button size="sm" onClick={() => void act(openNearby(own, minutes))}>{t(language, "packs.nearby.on")}</Button>
        </div>
      )}
      {error ? <p role="alert" className="text-destructive">{error}</p> : null}
      {boxes.length ? (
        <ul aria-label={t(language, "packs.nearby.boxes")} className="flex flex-col gap-1">
          {boxes.map((box) => {
            const name = box.label || box.id.slice(0, 8);
            return (
              <li key={box.id} className="flex items-center justify-between gap-2">
                <span className="min-w-0 truncate">{name} <span className="text-xs text-muted-foreground">{t(language, "packs.nearby.waiting", { count: String(box.items.length) })}</span></span>
                <Button size="sm" variant="ghost" onClick={() => void act(removeNearbyBox(box.id))}>{t(language, "packs.nearby.forget", { name })}</Button>
              </li>
            );
          })}
        </ul>
      ) : null}
    </section>
  );
}

export function nearbyLink(run: string, output: unknown): NearbyLink | null {
  const asked = (output as { nearby?: Partial<NearbyLink> & { file?: number } } | null)?.nearby;
  if (typeof asked?.box !== "string" || typeof asked.fragment !== "string") return null;
  const share = typeof asked.file === "number" ? { share: { run, index: asked.file } } : {};
  return { box: asked.box, fragment: asked.fragment, label: asked.label ?? "", ...share };
}

export function OpenNearby({ link }: { link: NearbyLink }) {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const nearby = useNearby();
  const [code, setCode] = React.useState<{ url: string; qr: Qr } | null>(null);
  const [error, setError] = React.useState("");
  const show = async () => {
    const made = await linkNearby(link);
    if (made.ok) setCode(made.data);
    setError(made.ok ? "" : made.error ?? t(language, "packs.failed"));
    await client.invalidateQueries({ queryKey });
  };
  if (code) {
    return (
      <div className="flex flex-col gap-2">
        <p className="text-sm text-warning">{t(language, "packs.nearby.secret")}</p>
        <Code {...code} />
      </div>
    );
  }
  const off = !nearby.data?.data.on;
  return (
    <div className="flex flex-wrap items-center gap-2 text-sm">
      <Button type="button" size="sm" disabled={off} onClick={() => void show()}>{t(language, "packs.nearby.show")}</Button>
      {off ? <span className="text-xs text-muted-foreground">{t(language, "packs.nearby.first")}</span> : null}
      {error ? <p role="alert" className="text-destructive">{error}</p> : null}
    </div>
  );
}

export function ReceivedItems({ pack, picked, onPick }: { pack: string; picked: NearbyItem[]; onPick: (picked: NearbyItem[]) => void }) {
  const language = useAppStore((state) => state.language);
  const nearby = useNearby();
  const items = (nearby.data?.data.boxes ?? []).filter((box) => box.pack === pack)
    .flatMap((box) => box.items.map((item) => ({ box: box.id, item: item.id, size: item.size, label: box.label || box.id.slice(0, 8) })));
  if (!items.length) return null;
  return (
    <fieldset className="flex max-h-40 flex-col gap-1 overflow-auto rounded-md border border-border p-2 text-sm">
      <legend className="px-1 text-xs text-muted-foreground">{t(language, "packs.nearby.received")}</legend>
      {items.map((one) => {
        const checked = picked.some((other) => same(one, other));
        const others = picked.filter((other) => !same(one, other));
        return (
          <label key={`${one.box}-${one.item}`} className="flex items-center gap-2">
            <input type="checkbox" checked={checked} onChange={() => onPick(checked ? others : [...others, { box: one.box, item: one.item }])} />
            <span className="min-w-0 break-words">{one.label} <span className="text-xs text-muted-foreground">{one.item} · {formatBytesCompact(one.size)}</span></span>
          </label>
        );
      })}
    </fieldset>
  );
}
