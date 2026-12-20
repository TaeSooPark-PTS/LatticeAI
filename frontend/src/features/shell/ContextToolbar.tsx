import type { ReactNode } from "react";

export function ContextToolbar({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="spatial-toolbar" role="toolbar" aria-label={label} onKeyDown={(event) => {
      const step = Number(event.key === "ArrowRight") - Number(event.key === "ArrowLeft");
      if (!step) return;
      const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>("button:enabled"));
      const index = buttons.indexOf(event.target as HTMLButtonElement);
      if (index >= 0) buttons[(index + step + buttons.length) % buttons.length]!.focus();
    }}>
      {children}
    </div>
  );
}
