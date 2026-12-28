import * as React from "react";
import type { Language } from "@/i18n";
import { asksForCommand, commandIsWaiting, takeWaitingCommand } from "./waiting";

const CommandPalette = React.lazy(() =>
  import("./CommandPalette").then((module) => ({ default: module.CommandPalette })),
);

export function CommandPaletteHost({ language }: { language: Language }) {
  const [activated, setActivated] = React.useState(commandIsWaiting);

  React.useEffect(() => {
    if (takeWaitingCommand()) setActivated(true);
  }, []);

  React.useEffect(() => {
    if (activated) return;
    const activate = () => setActivated(true);
    const onKey = (event: KeyboardEvent) => {
      if (asksForCommand(event)) {
        event.preventDefault();
        activate();
      }
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("lattice:open-command", activate);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("lattice:open-command", activate);
    };
  }, [activated]);

  if (!activated) return null;

  return (
    <React.Suspense fallback={null}>
      <CommandPalette language={language} initialOpen />
    </React.Suspense>
  );
}
