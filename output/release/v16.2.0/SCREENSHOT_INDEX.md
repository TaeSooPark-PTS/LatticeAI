# v16.2.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-31T00:22:25.259Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `332c05cab07948e2812681001f2dcb45187b47b2e2c2413c668c98cd8808f0a3`
- asset-manifest.mtime: `2026-12-31T00:21:30.086Z`
- asset-manifest.bytes: 11921
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T12:07:55.903Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 6566199d997604715af94b4290e9419dc07b3a8c810c1cdd2439c54e649b0b5c | Login |
| 02-recommended-models.png 9e429b03a9f76f77112b12c5de665b42d7a822e1b8e3a5cbbee830afe9dffde4 | Recommended Models |
| 03-install-load-progress.png 59328cc901ffb7c6deb31c67448d69dbe3c945276ee8c6ab1c290e658c441be3 | Install & Load progress |
| 04-brain-chat-home.png e5df44e67b009857d0e4e8171bb48eab1187a58ab3870de0f771932e392c8db2 | Brain Chat home |
| 05-memory-graph.png 3cf5e59d71a6e995f9b691070e49a85a2c9844d4320c5583e1df337f00d734ce | Memory Graph |
| 06-capture.png 2396d6af6e414ed23471343a5ce828b43ddbaef174e83a3071d39e1a578292b6 | Add Sources |
| 07-model-library.png 5ab9086d130ccdb02ba8815fcab5fcc460ee0cba69ce5a0174b71be1b142a7a0 | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png ae712c01dde3bd1129b7933916856de931d761d009dd3bdae71c67d20c0d47ee | Automation runs, named and status-spoken |
| 10-admin-console.png 5a907fa7e9ee155fa362fe564795a800fd16488e3e83abee76037207599b3e11 | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png dcbd4a569189dfe8b7c59bae0b08fd3331528a62ce772f20185f6b1298b19bfd | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
