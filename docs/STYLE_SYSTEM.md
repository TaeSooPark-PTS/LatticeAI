[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./STYLE_SYSTEM.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/STYLE_SYSTEM.md)

# Lattice AI style system (v15.9.0)

Current release: **15.9.0 — Lean 28-Crate Core & Native Engine**.

The React Studio source is the visual source of truth. `frontend/src/main.tsx` loads `styles.css` and `styles/experience.css`. Vite generates content-hashed assets; `scripts/build_frontend_assets.mjs` records the package version in `static/app/asset-manifest.json` and updates the service-worker cache version. Generated bundles stay outside Git.

## Ownership

| Source | Responsibility |
| --- | --- |
| `frontend/src/styles/tokens.css` | Semantic colors, type, spacing, motion and light/dark tokens |
| `frontend/src/styles/base.css` | Reset, typography and shared element behavior |
| `frontend/src/styles/core/` | Brain, onboarding, ingestion and approval layouts |
| `frontend/src/styles/experience/` | Product views, responsive layout and 3D surfaces |
| `frontend/src/components/ui/` | Typed React primitives and Tailwind variants |
| `frontend/src/routes.ts` | Routes and mode visibility |

Use semantic tokens for themed surfaces. Keep dynamic state selectors (`is-*`, depth, progress and third-party graph classes) when auditing CSS. A missing literal alone does not prove a generated class is dead. The 15.9.0 audit removed 358 unreachable rules or selector branches and the unused legacy token sheet.

## Setup and verification

Use Node.js 22.12+ and install dependencies with `npm ci`. After editing frontend source run `npm run typecheck:frontend`, `npm run test:frontend` and `npm run build:assets`. The initial JavaScript gzip closure must remain under 150 KiB. Keep heavy routes lazy.

Run `npm run test:visual` for responsive and interaction coverage. Regenerate release screenshots with `npm run release:evidence` after the final build; `npm run check:release-evidence-bound` binds the capture to both built assets and mock API fingerprints. Fixture screenshots demonstrate UI behavior, not live model inference.

Retain keyboard focus, reduced motion, live status announcements and truthful unavailable states. Mode visibility is a presentation rule; the host still authorizes every request. This cleanup changes no data format; use the prior release and a full data backup when reverting.
