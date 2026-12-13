import { useMutation } from "@tanstack/react-query";
import { latticeApi } from "@/api/client";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import { useAppStore } from "@/store/appStore";

export function DiagnosticsExportCard() {
  const language = useAppStore((state) => state.language);
  const bundle = useMutation({ mutationFn: () => latticeApi.exportDiagnostics() });
  const result = bundle.data;

  return (
    <Card data-testid="diagnostics-export-card">
      <CardHeader>
        <CardTitle>{t(language, "system.diagnostics.title")}</CardTitle>
        <CardDescription>{t(language, "system.diagnostics.detail")}</CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col items-start gap-3">
        <Button variant="outline" onClick={() => bundle.mutate()} disabled={bundle.isPending} aria-busy={bundle.isPending}>
          {t(language, bundle.isPending ? "system.diagnostics.exporting" : "system.diagnostics.export")}
        </Button>
        {!bundle.isPending && result?.ok ? (
          <p role="status" className="text-sm text-muted-foreground tabular-nums">
            {t(language, "system.diagnostics.done", { lines: result.lines })}
          </p>
        ) : null}
        {!bundle.isPending && result && !result.ok ? (
          <p role="alert" className="text-sm text-destructive">
            {t(language, "system.diagnostics.failed", { error: String(result.error) })}
          </p>
        ) : null}
      </CardContent>
    </Card>
  );
}
