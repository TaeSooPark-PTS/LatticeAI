# v16.0.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-20T11:27:31.546Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `36c159deb1279f93f9c7dfc4d4748a51e0b77338ba4f260f4d15bed6e551d7ba`
- asset-manifest.mtime: `2026-12-20T11:26:59.363Z`
- asset-manifest.bytes: 8190
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T10:15:37.881Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 21fcd2ec4a6dee3aeabb4dd75bb87451f10bbb2c9602a3b8beb6fa797fdda871 | Login |
| 02-recommended-models.png 89a8b7af9ccf3215675fa30f9b099049e871443d370d114db93bea96a3c7193a | Recommended Models |
| 03-install-load-progress.png efa24e5675467f72865e30680b498d56031c8e3ff635d04a284e585014debe93 | Install & Load progress |
| 04-brain-chat-home.png 4228c8b1db89a3f9bceba3bac4b6fd5a4c7b6e8add46e9df69de826d601bd0f2 | Brain Chat home |
| 05-memory-graph.png 37fb4e6f158a73b9b6bf6e8563d64c23a2f1867319b6ba93950aaa3bd4d64c50 | Memory Graph |
| 06-capture.png 743f787b1e680c99a1146b7f28898d5a495f77a5025b59016e1029d633687529 | Add Sources |
| 07-model-library.png 4d2f9a1ef30ecca2ab56f56c5d07a1b3b0132a89b8800c4b4dc6db05b469c99c | Model Library |
| 08-system.png 8a05a21f13bf7dc2ef578ce5351253905620b2b86e269c23eec7d9e06cec4b40 | System |
| 09-automation-runs.png 90ecfaf19271e583c4265c1394c55a2156f2eb49f3706682253d9c05255d9fee | Automation runs, named and status-spoken |
| 10-admin-console.png 9eea0f7692553eea28b64c6e9fd3956911c7d8d5528c2cb1baa822736996d5c0 | Separate Admin Console |
| 11-knowledge-journey.png 224044f61e23ea59c02d3ec288dca356f0db3f381381f142a161f6ff7177e748 | Material-to-memory steps |
| 12-review-center.png 8e2bacc0ea17ed44ea514c6904b56b377ba158b492859aed820cf9e69bfe2cca | Automation Review Center |
| 13-chronicle.png 34ccdefd2289795d026c0b405f780a067a76975d05997eea91be7f015cdf8df5 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
