import { describe, expect, it } from "vitest";

import { COPY, t } from "../i18n";
import {
  ADDONS_COPY,
  findForbiddenAddonTerms,
  formatAddonCardTitle,
  formatAddonChipLabel,
} from "./addons";

const catalogs = import.meta.glob(["./**/*.ts", "!./**/*.test.ts"], { eager: true });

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
  it("loads every i18n catalog including addons and packs", () => {
    expect(Object.keys(catalogs)).toContain("./addons.ts");
    expect(Object.keys(COPY.ko).some((key) => key.startsWith("packs."))).toBe(true);
  });

  it("keeps Korean and English keys aligned", () => {
    expect(Object.keys(ADDONS_COPY.ko).sort()).toEqual(Object.keys(ADDONS_COPY.en).sort());
    const addonKeys = (copy: Record<string, string>) =>
      Object.keys(copy).filter((key) => key.startsWith("addons.")).sort();
    expect(addonKeys(COPY.ko)).toEqual(addonKeys(COPY.en));
    expect(addonKeys(COPY.ko).length).toBeGreaterThan(0);
  });

  it("contains zero forbidden developer words across all loaded catalogs outside .details keys", () => {
    expect(findForbiddenAddonTerms(ADDONS_COPY)).toEqual([]);
    expect(findForbiddenAddonTerms(COPY)).toEqual([]);
  });

  it("rejects whole-word LoRA, QLoRA, adapter, Korean adapter forms, and bare pack abbreviations", () => {
    const violations = findForbiddenAddonTerms({
      en: {
        "addons.bad.lora": "Install LoRA now",
        "addons.bad.qlora": "Load a QLoRA",
        "addons.bad.plural": "Two adapters",
        "addons.bad.adapter": "Attach adapter",
        "addons.good.substring": "Ready for exploration",
        "addons.good.gpu": "GPU adapter ready",
        "addons.good.details": "LoRA adapter rank",
      },
      ko: {
        "addons.bad.koAdapter": "어댑터 등록",
        "addons.bad.koAdapterTypo": "어댑타 등록",
        "addons.bad.koParticle": "LoRA를 등록",
        "addons.bad.barePack": "이 팩을 등록합니다",
        "packs.good.barePack": "이 팩을 설치합니다",
        "addons.good.fullTerm": "이 특화 팩을 등록합니다",
        "addons.good.extendedPack": "확장 팩과는 다릅니다.",
        "addons.good.gpu": "GPU 어댑터 진단",
        "addons.good.details": "LoRA 어댑터 정보",
      },
    });

    expect(violations.map((item) => item.key).sort()).toEqual([
      "addons.bad.adapter",
      "addons.bad.barePack",
      "addons.bad.koAdapter",
      "addons.bad.koAdapterTypo",
      "addons.bad.koParticle",
      "addons.bad.lora",
      "addons.bad.plural",
      "addons.bad.qlora",
    ]);

    const allowlisted = findForbiddenAddonTerms(
      {
        en: { "diag.gpu": "Attach adapter" },
        ko: { "addons.bare": "이 팩을 등록합니다" },
      },
      { allowKey: (key) => key === "diag.gpu", checkBareKoreanPack: false },
    );
    expect(allowlisted).toEqual([]);
  });

  it("translates every stable adapter reason code in both languages", () => {
    for (const reason of REQUIRED_ERROR_REASONS) {
      const key = `addons.reason.${reason}`;
      expect(t("ko", key), `missing ko translation for ${key}`).not.toBe(key);
      expect(t("en", key), `missing en translation for ${key}`).not.toBe(key);
    }
  });

  it("uses the full user-facing terminology and formats chips and cards consistently", () => {
    expect(t("ko", "addons.title")).toBe("특화 팩");
    expect(t("en", "addons.title")).toBe("Add-ons");
    expect(t("ko", "packs.title")).toBe("확장 팩");
    expect(t("ko", "addons.chip", { model: "Qwen 4B", name: "코딩" })).toBe("Qwen 4B + 코딩 특화");
    expect(t("en", "addons.chip", { model: "Qwen 4B", name: "Coding" })).toBe("Qwen 4B + Coding");
    expect(t("ko", "addons.card", { name: "한국어" })).toBe("한국어 특화 팩");
    expect(t("en", "addons.card", { name: "Korean" })).toBe("Korean add-on");
    expect(formatAddonChipLabel("en", "Qwen 4B", null)).toBe("Qwen 4B");
    expect(formatAddonChipLabel("en", "Qwen 4B", "Coding")).toBe("Qwen 4B + Coding");
    expect(formatAddonChipLabel("ko", "Qwen 4B", "코딩")).toBe("Qwen 4B + 코딩 특화");
    expect(formatAddonCardTitle("en", "Korean")).toBe("Korean add-on");
    expect(formatAddonCardTitle("ko", "한국어")).toBe("한국어 특화 팩");
  });
});
