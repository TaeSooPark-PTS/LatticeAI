# v16.1.3 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-30T08:32:49.229Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `327bb9b9e1b79a9479f83a53ff917b28ac1e6547de37ba48782f9e05a8ca2af5`
- asset-manifest.mtime: `2026-12-30T08:32:19.424Z`
- asset-manifest.bytes: 11769
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T12:07:55.903Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 49c15bfbe940cf5307b87af9885c238c039c5defd27e6c720a26e942225a1964 | Login |
| 02-recommended-models.png 7bbc5706860629d91b92e2675041ff8a580a195170b95897853e76ddf273440f | Recommended Models |
| 03-install-load-progress.png 7b3bb137f3474a7331ce158ef1f6e7d2e98079b2c350362cf24eb92953101014 | Install & Load progress |
| 04-brain-chat-home.png 905e19f1fe5e404ae87c242c2dd3d11abfb09376d68fe5f9598d913897e6018d | Brain Chat home |
| 05-memory-graph.png 4c2858be86f847e1003a1e20cd3f00b9e591438c4f2be8bb31c823462e81b2d4 | Memory Graph |
| 06-capture.png cf8f8688be6187699d9e20eb9660b8507bf41307a3052f7048293535fa6caf24 | Add Sources |
| 07-model-library.png a07487e80d7089c03e111fd0d91846a96affa1384cc489101cd4c99e5e9f59e4 | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png ae712c01dde3bd1129b7933916856de931d761d009dd3bdae71c67d20c0d47ee | Automation runs, named and status-spoken |
| 10-admin-console.png afe7368b791d4d5e21e40a5901dd4161e09f36c36b8cce126ee2aa7329cf258a | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png a4ddd7b1e768f631419fe77f6077b28a5d4567b1253ccd597528984ca2e415a3 | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
