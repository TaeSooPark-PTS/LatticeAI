import * as React from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Trash2 } from "lucide-react";

import { latticeApi, type CloudProviderStatus } from "@/api/client";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { t, type Language } from "@/i18n";

const PROVIDER_DEFAULTS: Record<string, { baseUrl: string; model: string }> = {
  openai: { baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini" },
  anthropic: { baseUrl: "https://api.anthropic.com/v1", model: "claude-haiku-4-5" },
  openrouter: { baseUrl: "https://openrouter.ai/api/v1", model: "openai/gpt-4o-mini" },
  gemini: { baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash" },
  custom: { baseUrl: "", model: "" },
};

export function CloudProviderConfigForm({
  language,
  status,
}: {
  language: Language;
  status: CloudProviderStatus;
}) {
  const qc = useQueryClient();
  const [provider, setProvider] = React.useState(status.provider || "openai");
  const [model, setModel] = React.useState(status.model || PROVIDER_DEFAULTS.openai!.model);
  const [baseUrl, setBaseUrl] = React.useState("");
  const [apiKey, setApiKey] = React.useState("");
  const [feedback, setFeedback] = React.useState<{ ok: boolean; text: string } | null>(null);

  const save = useMutation({
    mutationFn: () =>
      latticeApi.configureCloudProvider({
        mode: "api_key",
        provider,
        api_key: apiKey.trim() || undefined,
        base_url: baseUrl.trim() || undefined,
        model: model.trim() || undefined,
      }),
    onSuccess: async (result) => {
      await qc.invalidateQueries({ queryKey: ["cloudStatus"] });
      if (!result.ok) {
        setFeedback({ ok: false, text: result.error || t(language, "ui.requestUnavailable") });
        return;
      }
      setApiKey("");
      const verified = result.data.configured;
      setFeedback({
        ok: verified,
        text: verified
          ? t(language, "system.network.cloudConfig.saved")
          : result.data.detail || t(language, "system.network.cloudConfig.savedUnverified"),
      });
    },
  });

  const clear = useMutation({
    mutationFn: () => latticeApi.clearCloudProvider(),
    onSuccess: async (result) => {
      await qc.invalidateQueries({ queryKey: ["cloudStatus"] });
      setApiKey("");
      setFeedback({
        ok: result.ok,
        text: result.ok
          ? t(language, "system.network.cloudConfig.cleared")
          : result.error || t(language, "ui.requestUnavailable"),
      });
    },
  });

  const handleProviderChange = (next: string) => {
    setProvider(next);
    const preset = PROVIDER_DEFAULTS[next];
    if (preset) {
      setModel(preset.model);
      setBaseUrl(next === "custom" ? "" : preset.baseUrl);
    }
  };

  const canSave = Boolean(apiKey.trim() || status.mode === "api_key");

  return (
    <div className="space-y-2 border-t border-border pt-2" data-testid="cloud-provider-config-form">
      <p className="flex items-center gap-1.5 text-xs font-medium">
        <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
        {t(language, "system.network.cloudConfig.title")}
      </p>
      <p className="text-xs text-muted-foreground">
        {t(language, "system.network.cloudConfig.hint")}
      </p>
      <div className="grid gap-2 sm:grid-cols-2">
        <select
          aria-label={t(language, "system.network.cloudConfig.provider")}
          data-testid="cloud-config-provider"
          value={provider}
          onChange={(event) => handleProviderChange(event.target.value)}
          className="rounded-md border border-border bg-background px-2 py-1 text-xs"
        >
          <option value="openai">{t(language, "system.network.cloudConfig.providerOpenai")}</option>
          <option value="anthropic">{t(language, "system.network.cloudConfig.providerAnthropic")}</option>
          <option value="openrouter">{t(language, "system.network.cloudConfig.providerOpenrouter")}</option>
          <option value="gemini">{t(language, "system.network.cloudConfig.providerGemini")}</option>
          <option value="custom">{t(language, "system.network.cloudConfig.custom")}</option>
        </select>
        <input
          type="text"
          data-testid="cloud-config-model"
          value={model}
          onChange={(event) => setModel(event.target.value)}
          placeholder={t(language, "system.network.cloudConfig.modelPlaceholder")}
          className="rounded-md border border-border bg-background px-2 py-1 text-xs"
        />
      </div>
      <div className="grid gap-2 sm:grid-cols-2">
        <input
          type="password"
          autoComplete="off"
          data-testid="cloud-config-api-key"
          value={apiKey}
          onChange={(event) => setApiKey(event.target.value)}
          placeholder={
            status.mode === "api_key"
              ? t(language, "system.network.cloudConfig.keyKeepPlaceholder")
              : t(language, "system.network.cloudConfig.keyPlaceholder")
          }
          className="rounded-md border border-border bg-background px-2 py-1 text-xs"
        />
        <input
          type="url"
          data-testid="cloud-config-base-url"
          value={baseUrl}
          onChange={(event) => setBaseUrl(event.target.value)}
          placeholder={t(language, "system.network.cloudConfig.baseUrlPlaceholder")}
          className="rounded-md border border-border bg-background px-2 py-1 text-xs"
        />
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          data-testid="cloud-config-save"
          disabled={!canSave || save.isPending}
          onClick={() => save.mutate()}
        >
          {t(language, "system.network.cloudConfig.save")}
        </Button>
        {status.configured ? (
          <Button
            size="sm"
            variant="ghost"
            data-testid="cloud-config-clear"
            disabled={clear.isPending}
            onClick={() => clear.mutate()}
          >
            <Trash2 className="mr-1 h-3.5 w-3.5" aria-hidden="true" />
            {t(language, "system.network.cloudConfig.clear")}
          </Button>
        ) : null}
        {feedback ? (
          <Badge variant={feedback.ok ? "success" : "warning"} data-testid="cloud-config-feedback">
            {feedback.text}
          </Badge>
        ) : null}
      </div>
    </div>
  );
}
