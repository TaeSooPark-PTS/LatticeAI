# v16.1.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-26T12:57:58.541Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `a72911c1a3a115cfbc1df7f78baa08edebb236fa02ef51208f27bbd3a3b56b86`
- asset-manifest.mtime: `2026-12-26T12:57:25.769Z`
- asset-manifest.bytes: 11680
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-25T11:26:20.197Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png efddb289ba19bcbcdf55e29c0530ea520ed9680f978fcf3c2cd75dc0ed4f8a08 | Login |
| 02-recommended-models.png 4d386aee1574dfc5c40f24368843be51f171c7e50afaf1afe426fac877f37d71 | Recommended Models |
| 03-install-load-progress.png 4fc8aa861e1dd70ae2c83d77b8c35c73d9cac704d676d8867df80bbace0de894 | Install & Load progress |
| 04-brain-chat-home.png f3efc3dc3afb8f2a0a6b390b7ec4d263b20f25e70b9160417b98856fb3ec43b2 | Brain Chat home |
| 05-memory-graph.png 0c23664d999874f9b707d965d87e4ec2892bf63561ff1be2d5f60d954992a58f | Memory Graph |
| 06-capture.png d8cb3cc4c42ba9dab9731f03f4250981be7b57ebf92e148fae982ece77e19554 | Add Sources |
| 07-model-library.png 9d7d98c63df07786e53aee3f9564f466672b1f457d8d58cc560f87b494bc1f0c | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png df03ff53e12f4f55c55cff8fccdf46331c978d989b624126aa06b918fc79ef27 | Automation runs, named and status-spoken |
| 10-admin-console.png 5a907fa7e9ee155fa362fe564795a800fd16488e3e83abee76037207599b3e11 | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png 3bbb4b43a8148c5c0c10994b78704ad61683d521e59d70ff88b60953b71b3a87 | Automation Review Center |
| 13-chronicle.png 5076a48caf7c0dead180ca261b394caeb4e822de3d04e954ee9bd642dfa8ca46 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
