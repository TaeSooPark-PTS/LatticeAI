import type { ApiResult } from "@/api/base";
import { t, type Language } from "@/i18n";
import "@/i18n/screen";

export function refusal(language: Language, result: ApiResult): string {
  const code = result.status === 401 || result.status === 403 ? "admin" : result.code ?? "failed";
  const key = `screen.refused.${code}`;
  const copy = t(language, key);
  return copy === key ? t(language, "screen.refused.failed") : copy;
}
