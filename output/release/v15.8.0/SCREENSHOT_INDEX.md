# v15.8.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-13T10:50:49.163Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `28d81a347131467912969ea2359207a0d62cd33c4a7f202df614c0e0fecd3292`
- asset-manifest.mtime: `2026-12-13T10:49:21.328Z`
- asset-manifest.bytes: 5933
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-12-06T13:49:23.591Z`
- mock-server.bytes: 108153
- mock-server.files: 12

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 37bc530d298028c51db3cbc3dbc01d0c284c6e955ae04c85ef205a6c2ac451b3 | Login |
| 02-recommended-models.png 9a4bf82cca696b4ddfd9b7f0cda5b8559934efba2de56eddf2ab9685c936ef64 | Recommended Models |
| 03-install-load-progress.png 447a2845b2b1244fcaa605cefbd3f4a7146a5720841d035fe57be7b7d56f7b43 | Install & Load progress |
| 04-brain-chat-home.png 86162216cbf01d789de166bcabee9176aec60806a53e52f08e4e63c43e2d1c01 | Brain Chat home |
| 05-memory-graph.png d2069faf959973ed365692ea8a25159aa8ddf6324f9873565d44d030bd57943f | Memory Graph |
| 06-capture.png f18eedd9508797dd1618056ed4f449b49ad402d2e2d8c60346d87047e405137b | Add Sources |
| 07-model-library.png 031d2d6b2aca3d85259c15a3a15cf85f94bfe355fc1956b04b6c6587e11336f6 | Model Library |
| 08-system.png 9446aae6f7a435defaca76125ea4fef1224d0b4a770604f09af07e208ab45f86 | System |
| 09-automation-runs.png 8e6bc5f9ab3d18ccd3051b4c1882e9c4354aec70c7c282809297cd3cb4e432b3 | Automation runs, named and status-spoken |
| 10-admin-console.png db830494a38deb5e8fa760ab40fbd461702b3641a08122f09d1366ac645c36c6 | Separate Admin Console |
| 11-knowledge-journey.png dca9c868fb80ffef5f1b7bb18e7728be4ec21f2273256fc4fceda6b44d8a084d | Material-to-memory steps |
| 12-review-center.png 674ab1323785972313446091f0778f42a73af8b564aca5d77cdeb48296228d5a | Automation Review Center |
| 13-chronicle.png d12d3824e314949279bcc6172be48dda1a13f9f8c69cc3d78028b08b4726b520 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
