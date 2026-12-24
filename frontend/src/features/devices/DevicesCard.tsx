import * as React from "react";
import { LazyPanel } from "@/components/ErrorBoundary";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import "@/i18n/workspace";
import { useAppStore } from "@/store/appStore";

const DevicesPanel = React.lazy(() => import("./DevicesPanel"));

export function DevicesCard() {
  const language = useAppStore((state) => state.language);
  const [open, setOpen] = React.useState(false);
  return (
    <Card data-testid="devices-card">
      <CardHeader className="flex-row items-start justify-between gap-3">
        <div>
          <CardTitle>{t(language, "system.devices.title")}</CardTitle>
          <CardDescription>{t(language, "system.devices.hint")}</CardDescription>
        </div>
        <Button size="sm" variant="outline" aria-expanded={open} onClick={() => setOpen(!open)}>{t(language, open ? "system.devices.close" : "system.devices.open")}</Button>
      </CardHeader>
      {open ? <CardContent><LazyPanel language={language}><DevicesPanel /></LazyPanel></CardContent> : null}
    </Card>
  );
}
