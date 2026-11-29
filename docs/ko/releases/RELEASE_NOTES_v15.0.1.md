[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.0.1.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v15.0.1.md)

# v15.0.1 — Native Runtime, Living Studio

- Hugging Face 다운로드는 기본적으로 커밋을 고정하고, 확인 가능한 SHA-256 다이제스트를 검증합니다. 캐시된 모델은 오프라인에서 계속 로드할 수 있습니다.
- 로컬 추론 요청은 리디렉션을 포함해 HTTP와 HTTPS URL만 허용합니다. Python 워커의 Bandit 검사에서 B615와 B310이 해소되었습니다.
- 영어와 한국어로 한 페이지 개발자 안내서를 추가하고 두 README를 간결하게 정리했습니다.
