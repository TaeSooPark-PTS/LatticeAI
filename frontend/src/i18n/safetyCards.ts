import { registerCopy } from "./registry";

registerCopy({
  ko: {
    "safetyCards.open": "관리",
    "safetyCards.close": "닫기",
    "safetyCards.lock": "데이터 잠금과 보안 키",
    "safetyCards.lock.hint": "이 컴퓨터에 저장된 기록을 암호화하고, 위험한 작업을 보안 키로 확인합니다.",
    "safetyCards.backups": "암호화 백업",
    "safetyCards.backups.hint": "바뀐 부분만 모아 저장하고, 원하는 때로 되돌립니다.",
    "safetyCards.erase": "작업 공간 완전 삭제",
    "safetyCards.erase.hint": "작업 공간의 기록과 그 키를 되돌릴 수 없게 지웁니다.",
    "safetyCards.redacted": "가린 문서 공유",
    "safetyCards.redacted.hint": "문서 일부를 가리고도 나머지가 원본 그대로임을 확인할 수 있는 파일을 만듭니다.",
  },
  en: {
    "safetyCards.open": "Manage",
    "safetyCards.close": "Close",
    "safetyCards.lock": "Data lock and security keys",
    "safetyCards.lock.hint": "Encrypts what is stored on this computer and has a security key confirm risky actions.",
    "safetyCards.backups": "Encrypted backups",
    "safetyCards.backups.hint": "Stores only what changed, and brings back the day you choose.",
    "safetyCards.erase": "Erase a workspace for good",
    "safetyCards.erase.hint": "Deletes the records of a workspace and their key. This cannot be undone.",
    "safetyCards.redacted": "Share a document with parts hidden",
    "safetyCards.redacted.hint": "Makes a file with parts hidden, where anyone can still check that the rest is unchanged.",
  },
});
