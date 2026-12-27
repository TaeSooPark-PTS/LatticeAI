# v16.1.1 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-27T05:51:09.374Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `9949dcc66d2e74bf1d48b8533660ae3af2dd3bf341e118f87e53dd37095de0d0`
- asset-manifest.mtime: `2026-12-27T05:50:38.982Z`
- asset-manifest.bytes: 11698
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-27T03:06:39.623Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png eaca0d8551012c6b422ce05c97dd602c9884eae330445103e0adcb820310d9d6 | Login |
| 02-recommended-models.png 285885f344ac89a58b0ae259e9d32d62950d970edc333d3f2aafe7baaf1b8157 | Recommended Models |
| 03-install-load-progress.png 35f39abfb5f059b760ca0f3e07d0c1887a60bf3a5bc38d682df5b338f5bf6cf8 | Install & Load progress |
| 04-brain-chat-home.png 05965c02b834ee29429acdf823d51b0195d51175045438b70003e72269ef3684 | Brain Chat home |
| 05-memory-graph.png 260464c21bb22bcd78907955a827bf1b9a85560a53864bcd1cc8233a66c132ae | Memory Graph |
| 06-capture.png 3b06927bfde1ab1e94e15e38c355d3a83f0ccc7d18f643fe55c7d1a751d36fe1 | Add Sources |
| 07-model-library.png 9d17ad79e76aca61b64642800a7060d48db79ee2969c68af15544f33734ce08e | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png ae712c01dde3bd1129b7933916856de931d761d009dd3bdae71c67d20c0d47ee | Automation runs, named and status-spoken |
| 10-admin-console.png 5a907fa7e9ee155fa362fe564795a800fd16488e3e83abee76037207599b3e11 | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png 0b7f89350985ab964f8cd8c602fabe9b3367827d579cc53007fb88db526eb5fc | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
