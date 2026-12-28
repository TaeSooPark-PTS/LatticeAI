# v16.1.2 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-28T16:04:56.441Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `3223cb19dcb003620f8c4ce9ac9338831f4cb662b77315db01c974d1f65906cd`
- asset-manifest.mtime: `2026-12-28T16:04:20.880Z`
- asset-manifest.bytes: 11769
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T12:07:55.903Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 2828f73f71636f4d2246edf9d632cbea834d881d57d2f7ce331d74424d25060f | Login |
| 02-recommended-models.png 81c84d029c35a7abf238507e426d4c2c2d9f57a786c2f6dc2b9f42b04046908f | Recommended Models |
| 03-install-load-progress.png af8f944c8d6be0c5ea342c49c1abcea7b9b98c8e399bb9c250da526e4d74c12a | Install & Load progress |
| 04-brain-chat-home.png b8074017aa66a10abac2c3b6cb8d1289af810fbdc57af1471b575d0e1e8c6128 | Brain Chat home |
| 05-memory-graph.png 5c5173d73839aabf871991676dd9ebb8267001c25f44f7d6d1e46adb35b69b6d | Memory Graph |
| 06-capture.png cf8f8688be6187699d9e20eb9660b8507bf41307a3052f7048293535fa6caf24 | Add Sources |
| 07-model-library.png 8409c2cba38994fa6b6e0a9038f6920fc8a2ac6191060a92b4daf10f02065f6d | Model Library |
| 08-system.png 59c438e52293e08390c0325564458310dc927f779598523cb48e313ce7ce5af8 | System |
| 09-automation-runs.png ae712c01dde3bd1129b7933916856de931d761d009dd3bdae71c67d20c0d47ee | Automation runs, named and status-spoken |
| 10-admin-console.png afe7368b791d4d5e21e40a5901dd4161e09f36c36b8cce126ee2aa7329cf258a | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png 4c6435f71583cfb741fa64a4bd1096aaff02317326876c69b64faa4877d6626c | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
