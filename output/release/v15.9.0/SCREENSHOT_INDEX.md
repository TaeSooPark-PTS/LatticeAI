# v15.9.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-14T09:31:27.147Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `8d00330ac3ace5ad47ff5094252615d3982358c45ba5874cd76e9163b83240f7`
- asset-manifest.mtime: `2026-12-14T09:28:28.221Z`
- asset-manifest.bytes: 5933
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-12-06T13:49:23.591Z`
- mock-server.bytes: 108153
- mock-server.files: 12

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 84c0890d2ca5c920620f13ca2221463acec7ad8b50d22dd13b54b48afd0bc21d | Login |
| 02-recommended-models.png 06462647a946b3f43b5e29d6985a0a9a662fef31c3045beb31b664624539a24a | Recommended Models |
| 03-install-load-progress.png 1731a410d4b3f74b31cc490f0a449b11db02d8fec121ba14f6925562a8443539 | Install & Load progress |
| 04-brain-chat-home.png f4a07ae87833f1663a542a4d9dbf55a4108ea3f2a5dea99509216a328db18472 | Brain Chat home |
| 05-memory-graph.png 2dd388e6a071fdfdcf7f0ec6e3f04e00b88bb31c72c4524442cdb994304efe7a | Memory Graph |
| 06-capture.png b940eb771c3177719265308a4c20e2a691e912f44baae6dca52ef11925114b56 | Add Sources |
| 07-model-library.png 512826d5380c0fbeffa8ce382b9804dd076f1912d8c16430997e9ae39029eb5c | Model Library |
| 08-system.png 93b37cfebc77e9843aeb87c6949f30752edfb71e2c0a58e0b2c9b613f249dba1 | System |
| 09-automation-runs.png 1e1bd0db5292139470942b77f9ed198694eab0e25996caa97a28c891003e3b71 | Automation runs, named and status-spoken |
| 10-admin-console.png db830494a38deb5e8fa760ab40fbd461702b3641a08122f09d1366ac645c36c6 | Separate Admin Console |
| 11-knowledge-journey.png dca9c868fb80ffef5f1b7bb18e7728be4ec21f2273256fc4fceda6b44d8a084d | Material-to-memory steps |
| 12-review-center.png 4cfce6aa051f9e4878738c554e69e87352b6f4884bc904f2f30dee8f46d5a379 | Automation Review Center |
| 13-chronicle.png d12d3824e314949279bcc6172be48dda1a13f9f8c69cc3d78028b08b4726b520 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
