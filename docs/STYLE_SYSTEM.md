[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./STYLE_SYSTEM.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/STYLE_SYSTEM.md)

# Lattice AI style system (v16.0.0)

Current release: **16.0.0 — Spatial Intelligence Studio**.

The React Studio source is the visual source of truth. `frontend/src/main.tsx` loads `styles.css` and `styles/experience.css`. Vite generates content-hashed assets; `scripts/build_frontend_assets.mjs` records the package version in `static/app/asset-manifest.json` and updates the service-worker cache version. Generated bundles stay outside Git.

## Ownership

| Source | Responsibility |
| --- | --- |
| `frontend/src/styles/tokens.css` | Semantic colors, dark/light spatial tokens (WCAG >= 4.5:1), type, spacing, motion |
| `frontend/src/styles/base.css` | Reset, typography and shared element behavior |
| `frontend/src/styles/core/` | `SpatialShell`, Brain, onboarding, ingestion and approval layouts |
| `frontend/src/styles/experience/` | All 10 overhauled Studio views, responsive layout and 3D PBR/PMREM surfaces |
| `frontend/src/assets/spatial/` | Seven Blender 5.3.1 deterministic textureless PBR `.glb` assets + `manifest.json` |
| `frontend/src/components/ui/` | Typed React primitives and Tailwind variants |
| `frontend/src/routes.ts` | Routes and mode visibility |

Use semantic tokens for themed surfaces. Keep dynamic state selectors (`is-*`, depth, progress and third-party graph classes) when auditing CSS. A missing literal alone does not prove a generated class is dead. The 15.9.0 audit removed 358 unreachable rules or selector branches and the unused legacy token sheet.

At 761 CSS pixels and wider, the rail groups Work, AI model and Settings in a separate navigation landmark. At 760 pixels and below, More provides those destinations. Keep the top bar blur over the opaque overlay token so text contrast stays independent of the scene.

The 3D explorer uses direct lighting, simpler instanced nodes, half-resolution buffers and a 24 fps cap on recognized software renderers. Other renderers build the reflection map after initialization. Asset parsing yields before decoding each GLB. These presentation changes require no data migration.

## Setup and verification

Use Node.js 22.12+ and install dependencies with `npm ci`. After editing frontend source run `npm run typecheck:frontend`, `npm run test:frontend` and `npm run build:assets`. The initial JavaScript gzip closure must remain under 150 KiB. Keep heavy routes lazy.

Run `npm run test:visual` for responsive and interaction coverage. Regenerate release screenshots with `npm run release:evidence` after the final build; `npm run check:release-evidence-bound` binds the capture to both built assets and mock API fingerprints. Fixture screenshots demonstrate UI behavior, not live model inference.

Retain keyboard focus, reduced motion, live status announcements and truthful unavailable states. Mode visibility is a presentation rule; the host still authorizes every request. This cleanup changes no data format; use the prior release and a full data backup when reverting.
