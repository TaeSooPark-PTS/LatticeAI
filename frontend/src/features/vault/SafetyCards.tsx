import * as React from "react";
import { LazyPanel } from "@/components/ErrorBoundary";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import "@/i18n/safetyCards";
import { useAppStore } from "@/store/appStore";

const PANELS = {
  lock: React.lazy(() => import("./LockPanel")),
  backups: React.lazy(() => import("./BackupsPanel")),
  erase: React.lazy(() => import("./ErasePanel")),
  redacted: React.lazy(() => import("./RedactedPanel")),
};

function SafetyCard({ name }: { name: keyof typeof PANELS }) {
  const language = useAppStore((state) => state.language);
  const [open, setOpen] = React.useState(false);
  const Panel = PANELS[name];
  const title = t(language, `safetyCards.${name}`);
  const action = t(language, open ? "safetyCards.close" : "safetyCards.open");
  return (
    <Card data-testid={`safety-${name}`}>
      <CardHeader className="flex-row items-start justify-between gap-3">
        <div>
          <CardTitle>{title}</CardTitle>
          <CardDescription>{t(language, `safetyCards.${name}.hint`)}</CardDescription>
        </div>
        <Button size="sm" variant="outline" aria-label={`${title}: ${action}`} aria-expanded={open} onClick={() => setOpen(!open)}>{action}</Button>
      </CardHeader>
      {open ? <CardContent><LazyPanel language={language}><Panel /></LazyPanel></CardContent> : null}
    </Card>
  );
}

export function SafetyCards() {
  return (
    <>
      <SafetyCard name="lock" />
      <SafetyCard name="backups" />
      <SafetyCard name="erase" />
      <SafetyCard name="redacted" />
    </>
  );
}
