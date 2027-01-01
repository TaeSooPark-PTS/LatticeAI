import { registerCopy } from "./registry";
import type { Language, NamespaceCopy } from "./types";

export const ADDONS_COPY: NamespaceCopy = {
  ko: {
    "addons.title": "특화 팩",
    "addons.hint": "특화 팩은 모델이 한 가지 일을 더 잘하게 합니다. 권한을 받아 실행되는 확장 팩과는 다릅니다.",
    "addons.card": "{name} 특화 팩",
    "addons.cardTitle": "{name} 특화 팩",
    "addons.chip": "{model} + {name} 특화",
    "addons.chipWithAddon": "{model} + {name} 특화",
    "addons.none": "아직 특화 팩이 없습니다.",
    "addons.empty": "등록된 특화 팩이 없습니다.",
    "addons.register": "특화 팩 등록",
    "addons.remove": "삭제",
    "addons.registerAsNew": "새 특화 팩으로 등록",
    "addons.detailsOpen": "자세히 보기",
    "addons.action.register": "특화 팩 등록",
    "addons.action.registerNew": "새로 등록",
    "addons.action.remove": "삭제",
    "addons.action.attach": "이 모델에서 사용",
    "addons.action.detach": "사용 해제",
    "addons.action.revoke": "폐기",
    "addons.action.details": "자세히 보기",
    "addons.action.openWebStudio": "Web Studio에서 열기",
    "addons.origin.official": "공식",
    "addons.origin.pinned": "등록됨",
    "addons.register.ask": "{name} 특화 팩을 등록할까요?",
    "addons.register.warning": "등록하면 파일이 그대로인지만 확인합니다. 파일이 안전하다는 뜻은 아닙니다. 믿을 수 있는 곳에서 받은 파일만 등록하세요.",
    "addons.state.found": "발견됨, 사용 안 함",
    "addons.state.verified": "등록됨, 확인 대기 중",
    "addons.state.evaluating": "확인 중",
    "addons.state.ready": "준비됨",
    "addons.state.readyLowQuality": "준비됨, 품질이 기준보다 낮음",
    "addons.state.readyBelowMark": "준비됨, 품질이 기준보다 낮음",
    "addons.state.rejected": "확인을 통과하지 못함",
    "addons.state.attaching": "불러오는 중",
    "addons.state.attached": "이 모델에서 사용 중",
    "addons.state.detaching": "해제하는 중",
    "addons.state.failed": "불러오지 못함",
    "addons.state.blocked": "파일이 바뀌어 이 특화 팩을 중지했습니다",
    "addons.state.revoked": "폐기되어 사용할 수 없음",
    "addons.state.unknown": "확인 필요",
    "addons.unavailable": "지금은 이 특화 팩을 쓸 수 없습니다. 특화 팩 없이 대신 답하지 않았습니다.",
    "addons.reason.not_registered": "이 특화 팩은 아직 등록되지 않았습니다. 사용하기 전에 등록해 주세요.",
    "addons.reason.untrusted_signature": "이 특화 팩의 서명을 신뢰할 수 없습니다.",
    "addons.reason.revoked": "이 특화 팩은 폐기되어 사용할 수 없습니다.",
    "addons.reason.workspace_mismatch": "현재 작업 공간에서는 이 특화 팩을 사용할 수 없습니다.",
    "addons.reason.stale_generation": "모델 상태가 변경되었습니다. 새로 고친 뒤 다시 시도해 주세요.",
    "addons.reason.busy": "이 모델은 현재 사용 중입니다. 실행 중인 요청이 끝난 뒤 다시 시도해 주세요.",
    "addons.reason.not_evaluated": "이 특화 팩은 아직 확인을 통과하지 않았습니다.",
    "addons.reason.not_attached": "이 특화 팩은 선택한 모델에서 현재 사용 중이 아닙니다.",
    "addons.reason.pin_mismatch": "파일이 바뀌어 이 특화 팩을 중지했습니다.",
    "addons.reason.digest_mismatch": "파일이 바뀌어 이 특화 팩을 중지했습니다.",
    "addons.reason.base_mismatch": "이 특화 팩은 선택한 기본 모델과 일치하지 않습니다.",
    "addons.reason.unsupported_method": "이 특화 팩 방식은 지원하지 않습니다.",
    "addons.reason.unsupported_engine": "이 모델 엔진에서는 이 특화 팩을 지원하지 않습니다.",
    "addons.reason.malformed_adapter": "이 특화 팩 파일이 손상되었거나 읽을 수 없습니다.",
    "addons.reason.adapter_budget": "지금은 이 특화 팩을 불러올 여유 메모리가 부족합니다.",
    "addons.reason.adapter_unavailable": "지금은 이 특화 팩을 쓸 수 없습니다. 특화 팩 없이 대신 답하지 않았습니다.",
    "addons.reason.security_key_required": "보안 키 서명이 필요합니다. Web Studio에서 이어서 진행해 주세요.",
    "addons.reason.unknown": "확인 필요",
    "addons.swarm.unknownSize": "모름",
    "addons.swarm.effectiveWorkers": "×{requested} (한 번에 {effective}명)",
    "addons.digest.details": "어댑터 SHA-256: {sha256}",
    "addons.digestLabel.details": "SHA-256 다이제스트",
    "addons.expectedDigest.details": "기대한 SHA-256",
    "addons.foundDigest.details": "확인된 SHA-256",
    "addons.changed.details": "등록한 SHA-256: {expected}\n현재 SHA-256: {found}",
    "addons.rank.details": "LoRA rank",
    "addons.scale.details": "어댑터 배율",
    "addons.engine.details": "엔진: {engine}, LoRA rank {rank}, 배율 {scale}",
    "addons.engineLabel.details": "엔진",
    "addons.reason.details": "이유 코드: {reason}",
    "addons.reasonCode.details": "원본 이유 코드",
    "addons.format.details": "LoRA 어댑터 형식",
  },
  en: {
    "addons.title": "Add-ons",
    "addons.hint": "An add-on makes a model better at one kind of work. It is not a pack, which is a program with rights of its own.",
    "addons.card": "{name} add-on",
    "addons.cardTitle": "{name} add-on",
    "addons.chip": "{model} + {name}",
    "addons.chipWithAddon": "{model} + {name}",
    "addons.none": "No add-ons yet.",
    "addons.empty": "No add-ons registered yet.",
    "addons.register": "Register add-on",
    "addons.remove": "Remove",
    "addons.registerAsNew": "Register as a new add-on",
    "addons.detailsOpen": "Details",
    "addons.action.register": "Register add-on",
    "addons.action.registerNew": "Register as new",
    "addons.action.remove": "Remove",
    "addons.action.attach": "Use with this model",
    "addons.action.detach": "Stop using",
    "addons.action.revoke": "Revoke",
    "addons.action.details": "Details",
    "addons.action.openWebStudio": "Open in Web Studio",
    "addons.origin.official": "Official",
    "addons.origin.pinned": "Registered",
    "addons.register.ask": "Register the add-on {name}?",
    "addons.register.warning": "Registering only makes sure that the file stays the same. It does not mean that the file is safe. Register only files from a source you trust.",
    "addons.state.found": "Found, not in use",
    "addons.state.verified": "Registered, waiting for the check",
    "addons.state.evaluating": "Checking",
    "addons.state.ready": "Ready",
    "addons.state.readyLowQuality": "Ready, quality below the mark",
    "addons.state.readyBelowMark": "Ready, quality below the mark",
    "addons.state.rejected": "Did not pass the check",
    "addons.state.attaching": "Loading",
    "addons.state.attached": "In use with this model",
    "addons.state.detaching": "Removing from model",
    "addons.state.failed": "Could not load",
    "addons.state.blocked": "The file has changed, so this add-on was stopped",
    "addons.state.revoked": "Revoked and disabled",
    "addons.state.unknown": "Needs attention",
    "addons.unavailable": "This add-on is not available now. Nothing was answered without it.",
    "addons.reason.not_registered": "This add-on is not registered yet. Register it before use.",
    "addons.reason.untrusted_signature": "This add-on's signature could not be trusted.",
    "addons.reason.revoked": "This add-on has been revoked and cannot be used.",
    "addons.reason.workspace_mismatch": "This add-on is not available in the current workspace.",
    "addons.reason.stale_generation": "The model state changed. Refresh and try again.",
    "addons.reason.busy": "This model is currently in use. Wait for running requests to finish and try again.",
    "addons.reason.not_evaluated": "This add-on has not passed its check yet.",
    "addons.reason.not_attached": "This add-on is not currently in use with the selected model.",
    "addons.reason.pin_mismatch": "The file has changed, so this add-on was stopped.",
    "addons.reason.digest_mismatch": "The file has changed, so this add-on was stopped.",
    "addons.reason.base_mismatch": "This add-on does not match the selected base model.",
    "addons.reason.unsupported_method": "This add-on method is not supported.",
    "addons.reason.unsupported_engine": "This model engine does not support this add-on.",
    "addons.reason.malformed_adapter": "This add-on file is incomplete or unreadable.",
    "addons.reason.adapter_budget": "There is not enough free memory to load this add-on right now.",
    "addons.reason.adapter_unavailable": "This add-on is not available now. Nothing was answered without it.",
    "addons.reason.security_key_required": "Security key signing is required. Continue in Web Studio.",
    "addons.reason.unknown": "Needs attention",
    "addons.swarm.unknownSize": "Unknown",
    "addons.swarm.effectiveWorkers": "×{requested} ({effective} at a time)",
    "addons.digest.details": "Adapter SHA-256: {sha256}",
    "addons.digestLabel.details": "SHA-256 digest",
    "addons.expectedDigest.details": "Expected SHA-256",
    "addons.foundDigest.details": "Found SHA-256",
    "addons.changed.details": "Registered SHA-256: {expected}\nCurrent SHA-256: {found}",
    "addons.rank.details": "LoRA rank",
    "addons.scale.details": "Adapter scale",
    "addons.engine.details": "Engine: {engine}, LoRA rank {rank}, scale {scale}",
    "addons.engineLabel.details": "Engine",
    "addons.reason.details": "Reason code: {reason}",
    "addons.reasonCode.details": "Raw reason code",
    "addons.format.details": "LoRA adapter format",
  },
};

registerCopy(ADDONS_COPY);

const FORBIDDEN_EN_WORDS = /\b(?:q?loras?|adapters?)\b/i;
const FORBIDDEN_KO_WORDS = /어댑터|어댑타/;
const ALLOWED_DIAGNOSTIC_EXCEPTIONS = /\bgpu\s+adapters?\b|gpu\s*어댑터/gi;
const BARE_KO_PACK =
  /(?<![가-힣])(?<!특화\s)(?<!확장\s)팩(?=\s|$|[.,!?:;'"()[\]]|(?:을|를|이|가|은|는|의|에|도|만|로|으로|와|과|들))/;

export interface AddonCopyViolation {
  language: Language;
  key: string;
  value: string;
  rule: string;
}

export interface AddonTermCheckOptions {
  allowKey?: (key: string) => boolean;
  checkBareKoreanPack?: boolean;
}

export function findForbiddenAddonTerms(
  copy: NamespaceCopy,
  options: AddonTermCheckOptions = {},
): AddonCopyViolation[] {
  const { allowKey, checkBareKoreanPack = true } = options;
  const violations: AddonCopyViolation[] = [];
  for (const language of ["en", "ko"] as const) {
    for (const [key, value] of Object.entries(copy[language])) {
      if (key.endsWith(".details") || allowKey?.(key)) continue;
      const scrubbed = value.replaceAll(ALLOWED_DIAGNOSTIC_EXCEPTIONS, "");
      if (FORBIDDEN_EN_WORDS.test(scrubbed)) {
        violations.push({ language, key, value, rule: "forbidden_developer_word" });
      }
      if (language === "ko" && FORBIDDEN_KO_WORDS.test(scrubbed)) {
        violations.push({ language, key, value, rule: "forbidden_korean_adapter_word" });
      }
      if (
        language === "ko" &&
        checkBareKoreanPack &&
        key.startsWith("addons.") &&
        BARE_KO_PACK.test(scrubbed)
      ) {
        violations.push({ language, key, value, rule: "bare_korean_pack_word" });
      }
    }
  }
  return violations;
}

export function formatAddonChipLabel(
  language: Language,
  modelName: string,
  addonName?: string | null,
): string {
  const model = modelName.trim();
  const addon = addonName?.trim() ?? "";
  if (!addon) return model;
  return language === "ko" ? `${model} + ${addon} 특화` : `${model} + ${addon}`;
}

export function formatAddonCardTitle(language: Language, addonName: string): string {
  const addon = addonName.trim();
  return language === "ko" ? `${addon} 특화 팩` : `${addon} add-on`;
}
