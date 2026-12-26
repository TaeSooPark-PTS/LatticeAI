import * as React from "react";
import { useQuery } from "@tanstack/react-query";
import { listPacks } from "@/api/packs";
import "@/i18n/labs";
import type { Language } from "@/i18n";
import { HandMoves } from "./HandMoves";
import { noteLabs, useLabs } from "./labs";
import { QuietCard } from "./QuietCard";

export default function LabsHost({ language }: { language: Language }) {
  const on = useLabs((state) => state.on);
  const packs = useQuery({ queryKey: ["packs"], queryFn: listPacks });
  const listed = packs.data?.ok ? packs.data.data.packs : undefined;
  React.useEffect(() => { if (listed) noteLabs(listed); }, [listed]);
  if (!listed) return null;
  return (
    <div className="labs-corner">
      {on.includes("ambient-proactive") ? <QuietCard language={language} /> : null}
      {on.includes("hand-gesture-cmd") ? <HandMoves language={language} /> : null}
    </div>
  );
}
