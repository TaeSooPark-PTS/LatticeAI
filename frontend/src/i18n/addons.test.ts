import { describe, expect, it } from "vitest";

import { t } from "../i18n";
import {
  ADDONS_COPY,
  findForbiddenAddonTerms,
  formatAddonCardTitle,
  formatAddonChipLabel,
} from "./addons";

const REQUIRED_ERROR_REASONS = [
  "not_registered",
  "untrusted_signature",
  "revoked",
  "workspace_mismatch",
  "stale_generation",
  "busy",
  "not_evaluated",
  "not_attached",
  "pin_mismatch",
  "digest_mismatch",
  "base_mismatch",
  "unsupported_method",
  "unsupported_engine",
  "malformed_adapter",
  "adapter_budget",
  "adapter_unavailable",
  "security_key_required",
  "unknown",
] as const;

describe("addons i18n catalog", () => {
  it("keeps Korean and English keys aligned", () => {
    expect(Object.keys(ADDONS_COPY.ko).sort()).toEqual(Object.keys(ADDONS_COPY.en).sort());
  });

  it("contains zero forbidden developer words outside .details keys", () => {
    expect(findForbiddenAddonTerms(ADDONS_COPY)).toEqual([]);
  });

  it("rejects whole-word LoRA, adapter, Korean adapter, and bare pack abbreviations", () => {
    const violations = findForbiddenAddonTerms({
      en: {
        "addons.bad.lora": "Install LoRA now",
        "addons.bad.adapter": "Attach adapter",
        "addons.good.substring": "Ready for exploration",
        "addons.good.gpu": "GPU adapter ready",
        "addons.good.details": "LoRA adapter rank",
      },
      ko: {
        "addons.bad.koAdapter": "어댑터 등록",
        "addons.bad.barePack": "이 팩을 등록합니다",
        "addons.good.fullTerm": "이 특화 팩을 등록합니다",
        "addons.good.gpu": "GPU 어댑터 진단",
        "addons.good.details": "LoRA 어댑터 정보",
      },
    });

    expect(violations.map((item) => item.key).sort()).toEqual([
      "addons.bad.adapter",
      "addons.bad.barePack",
      "addons.bad.koAdapter",
      "addons.bad.lora",
    ]);
  });

  it("translates every stable adapter reason code in both languages", () => {
    for (const reason of REQUIRED_ERROR_REASONS) {
      const key = `addons.reason.${reason}`;
      expect(t("ko", key), `missing ko translation for ${key}`).not.toBe(key);
      expect(t("en", key), `missing en translation for ${key}`).not.toBe(key);
    }
  });

  it("formats model chips and card titles according to the v16.3 terminology rules", () => {
    expect(formatAddonChipLabel("en", "Qwen 4B", null)).toBe("Qwen 4B");
    expect(formatAddonChipLabel("en", "Qwen 4B", "Coding")).toBe("Qwen 4B + Coding");
    expect(formatAddonChipLabel("ko", "Qwen 4B", "코딩")).toBe("Qwen 4B + 코딩 특화");
    expect(formatAddonCardTitle("en", "Korean")).toBe("Korean add-on");
    expect(formatAddonCardTitle("ko", "한국어")).toBe("한국어 특화 팩");
  });
});
