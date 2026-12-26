# v16.1.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-26T08:58:02.068Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `3ee92afe71e1b99ee9f2ec75576155b883cf78b9e5797ec344ecde3c01da7baa`
- asset-manifest.mtime: `2026-12-26T08:57:01.828Z`
- asset-manifest.bytes: 11756
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-25T11:26:20.197Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png e7ba30edd1a96a52ced4d12878b6794bc6faf9288b51846adfc5293fe55616b6 | Login |
| 02-recommended-models.png f8d777641477ebee13b9795a189891e8b79038805ac042c4cd80d99b9f4f490a | Recommended Models |
| 03-install-load-progress.png 36a6c1107e2a5b57dc6f9fcac188da109623009eefc26a3d6f9da4fc6c01f33d | Install & Load progress |
| 04-brain-chat-home.png d1d362a59a03567c2465f8fc04a5bce9636a790c2210b8cc7f408aa6b657669c | Brain Chat home |
| 05-memory-graph.png 953bb100c6e91ecd099adbbd2f66fefe030a5d66394610d6ead7da61d016ef83 | Memory Graph |
| 06-capture.png 58c584e19276b654ee59b646cb4a1e7e2c594eabdd7e7036675706afed6b1839 | Add Sources |
| 07-model-library.png 53b16e3dc11fc371975d45e4e960161e7806c6637dcd7dd74e68b4473dd8753f | Model Library |
| 08-system.png dda29ea6f81a7d5ce5cd1b54ce3e23f879613828ef07df9925aef3fa291029ed | System |
| 09-automation-runs.png 657eec0bdfff800ca7b604fdb10e4af64ab03893c860dbbc4e4afad64a59e95e | Automation runs, named and status-spoken |
| 10-admin-console.png 9eea0f7692553eea28b64c6e9fd3956911c7d8d5528c2cb1baa822736996d5c0 | Separate Admin Console |
| 11-knowledge-journey.png 224044f61e23ea59c02d3ec288dca356f0db3f381381f142a161f6ff7177e748 | Material-to-memory steps |
| 12-review-center.png f4f71c547f9fa7b58db3b7b3199098dc7013a3081a79bc503cd3d96a23429571 | Automation Review Center |
| 13-chronicle.png 54de377c0c976e6781876b8c2003eb3fd4c996c78ae045283204a8f86ad8f1a1 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
