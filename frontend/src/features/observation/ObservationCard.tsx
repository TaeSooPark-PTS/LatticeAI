import * as React from "react";
import { LazyPanel } from "@/components/ErrorBoundary";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import "@/i18n/observation";
import { useAppStore } from "@/store/appStore";

const ObservationPanel = React.lazy(() => import("./ObservationPanel"));

export function ObservationCard() {
  const language = useAppStore((state) => state.language);
  const [open, setOpen] = React.useState(false);
  return (
    <Card data-testid="observation-card">
      <CardHeader className="flex-row items-start justify-between gap-3">
        <div>
          <CardTitle>{t(language, "observation.title")}</CardTitle>
          <CardDescription>{t(language, "observation.hint")}</CardDescription>
        </div>
        <Button size="sm" variant="outline" aria-label={`${t(language, "observation.title")}: ${t(language, open ? "observation.close" : "observation.open")}`} aria-expanded={open} onClick={() => setOpen(!open)}>{t(language, open ? "observation.close" : "observation.open")}</Button>
      </CardHeader>
      {open ? <CardContent><LazyPanel language={language}><ObservationPanel /></LazyPanel></CardContent> : null}
    </Card>
  );
}
