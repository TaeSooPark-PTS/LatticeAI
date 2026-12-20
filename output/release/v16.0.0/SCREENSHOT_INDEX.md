# v16.0.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-20T11:09:34.744Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `b89410661e3f233dbdc6af60c7f6d6fd8f21b4651a6eb0336afec07609786849`
- asset-manifest.mtime: `2026-12-20T11:09:04.364Z`
- asset-manifest.bytes: 8190
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T10:15:37.881Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png d7e393e1146483401e968898af0f666859d94131e85ad21653221988c5c1d4e9 | Login |
| 02-recommended-models.png 70b00a5063be8772f75ce0bea4245e177bfc5936ec3f9d3f1cedadc1db1b59da | Recommended Models |
| 03-install-load-progress.png be857f1dad7416629fe5feb7916475e8adcbf86b5d0d087bae1dceaf7cf30e24 | Install & Load progress |
| 04-brain-chat-home.png 8e421c2747bf03bb94d87411849cd028973d385ae77efb9641df6d8cee74797c | Brain Chat home |
| 05-memory-graph.png 1da87b642c7c8aa984895b4715f06e2f71f33792dbb193b9f956c2978939449a | Memory Graph |
| 06-capture.png 743f787b1e680c99a1146b7f28898d5a495f77a5025b59016e1029d633687529 | Add Sources |
| 07-model-library.png 0360692b55972f37062fc6be590d5d71f427388a207c55d81439b825560b1528 | Model Library |
| 08-system.png 624ca05c49835c4fe02f64ec161d9f5ecd5c62736b31dfd7dc638eb987e5af7b | System |
| 09-automation-runs.png 90ecfaf19271e583c4265c1394c55a2156f2eb49f3706682253d9c05255d9fee | Automation runs, named and status-spoken |
| 10-admin-console.png 9eea0f7692553eea28b64c6e9fd3956911c7d8d5528c2cb1baa822736996d5c0 | Separate Admin Console |
| 11-knowledge-journey.png 224044f61e23ea59c02d3ec288dca356f0db3f381381f142a161f6ff7177e748 | Material-to-memory steps |
| 12-review-center.png 8e2bacc0ea17ed44ea514c6904b56b377ba158b492859aed820cf9e69bfe2cca | Automation Review Center |
| 13-chronicle.png 34ccdefd2289795d026c0b405f780a067a76975d05997eea91be7f015cdf8df5 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
