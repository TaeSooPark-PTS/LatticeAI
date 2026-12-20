[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../STYLE_SYSTEM.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./STYLE_SYSTEM.md)

# Lattice AI 스타일 시스템 (v16.0.0)

현재 릴리스: **16.0.0 — Spatial Intelligence Studio**.

React Studio 소스를 시각 디자인의 기준으로 사용합니다. `frontend/src/main.tsx`는 `styles.css`와 `styles/experience.css`를 불러옵니다. Vite가 콘텐츠 해시를 포함한 에셋을 생성하고 `scripts/build_frontend_assets.mjs`가 `static/app/asset-manifest.json`에 패키지 버전을 기록하며 서비스 워커 캐시 버전을 갱신합니다. 생성 번들은 Git에 포함하지 않습니다.

## 책임

| 소스 | 책임 |
| --- | --- |
| `frontend/src/styles/tokens.css` | 시맨틱 색상, 다크/라이트 공간 토큰(WCAG 대비 >= 4.5:1), 글자, 간격, 모션 |
| `frontend/src/styles/base.css` | 초기화, 타이포그래피와 공통 요소 동작 |
| `frontend/src/styles/core/` | `SpatialShell`, Brain, 온보딩, 수집과 승인 레이아웃 |
| `frontend/src/styles/experience/` | 전면 개편된 10개 스튜디오 화면, 반응형 배치와 3D PBR/PMREM 표면 |
| `frontend/src/assets/spatial/` | Blender 5.3.1 결정론적 무텍스처 PBR `.glb` 7종 및 `manifest.json` |
| `frontend/src/components/ui/` | 타입을 지정한 React 기본 컴포넌트와 Tailwind 변형 |
| `frontend/src/routes.ts` | 경로와 모드별 표시 |

테마 표면에는 시맨틱 토큰을 사용합니다. CSS를 점검할 때 동적 상태 선택자(`is-*`, 깊이, 진행률, 외부 그래프 클래스)를 보존합니다. 리터럴이 없다는 이유만으로 생성 클래스를 삭제하지 않습니다. 15.9.0 점검에서는 도달하지 않는 규칙이나 선택자 분기 358개와 미사용 이전 토큰 시트를 제거했습니다.

너비가 761 CSS 픽셀 이상이면 사이드바에서 작업, AI 모델, 설정을 별도의 탐색 영역으로 묶습니다. 760픽셀 이하에서는 더보기 메뉴에서 이 화면으로 이동합니다. 장면에 따라 글자 대비가 달라지지 않도록 상단 바의 불투명 오버레이 토큰 위에 흐림 효과를 적용합니다.

3D 탐색기는 소프트웨어 렌더러를 감지하면 직접 조명과 단순한 인스턴스 노드를 사용하고 버퍼 해상도를 절반으로 줄이며 초당 최대 24프레임을 그립니다. 그 외의 렌더러에서는 초기화 후 반사 맵을 생성합니다. 각 GLB 파일을 해석하기 전에 브라우저가 다른 작업을 처리할 수 있게 합니다. 이 화면 변경에는 데이터 마이그레이션이 필요하지 않습니다.

## 준비와 검증

Node.js 22.12+에서 `npm ci`로 의존성을 설치합니다. 프런트엔드 수정 후 `npm run typecheck:frontend`, `npm run test:frontend`, `npm run build:assets`를 실행합니다. 초기 JavaScript gzip 합계는 150 KiB 미만이어야 하며 무거운 경로는 지연 로딩합니다.

반응형 화면과 상호 작용은 `npm run test:visual`로 확인합니다. 최종 빌드 후 `npm run release:evidence`로 릴리스 화면을 다시 캡처합니다. `npm run check:release-evidence-bound`는 빌드 에셋과 모의 API 지문을 모두 확인합니다. 픽스처 화면은 UI 동작을 보여주며 실제 모델 추론의 증거는 아닙니다.

키보드 포커스, 모션 줄이기, 상태 안내와 정직한 사용 불가 표시를 유지합니다. 모드별 표시는 표현 규칙이며 요청 권한은 여전히 호스트가 확인합니다. 이번 정리는 데이터 형식을 바꾸지 않으며 되돌릴 때 이전 릴리스와 전체 데이터 백업을 사용합니다.
