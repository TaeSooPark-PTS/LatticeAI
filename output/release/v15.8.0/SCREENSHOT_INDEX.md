# v15.8.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-13T11:15:51.417Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `818e5cf2617475418ddf9eac00809d242669655d61f8ca115a1167208e4c6e53`
- asset-manifest.mtime: `2026-12-13T11:14:41.395Z`
- asset-manifest.bytes: 5933
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-12-06T13:49:23.591Z`
- mock-server.bytes: 108153
- mock-server.files: 12

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 22ee4a34c534d7592c2302f24497bec52498c241929ec9e9dd3036196fdae8d6 | Login |
| 02-recommended-models.png dcd4314c5f66ef003983601ceaa23f7f5789c18d37377fdee6082584481cd5de | Recommended Models |
| 03-install-load-progress.png 4c9f38c32936c0fd0e51a9915d4e66675f426bfa06c4580d6904ffec98ca2002 | Install & Load progress |
| 04-brain-chat-home.png 8cf126ab4013e1a4c6997c20159a876ae78803706b60c31c5d47d6141e3f42c8 | Brain Chat home |
| 05-memory-graph.png 63a10ddae6fd93da8808953b9edf7ebe7e490cf9cbc57743e35379865c8269a9 | Memory Graph |
| 06-capture.png f18eedd9508797dd1618056ed4f449b49ad402d2e2d8c60346d87047e405137b | Add Sources |
| 07-model-library.png 031d2d6b2aca3d85259c15a3a15cf85f94bfe355fc1956b04b6c6587e11336f6 | Model Library |
| 08-system.png 9446aae6f7a435defaca76125ea4fef1224d0b4a770604f09af07e208ab45f86 | System |
| 09-automation-runs.png 8e6bc5f9ab3d18ccd3051b4c1882e9c4354aec70c7c282809297cd3cb4e432b3 | Automation runs, named and status-spoken |
| 10-admin-console.png db830494a38deb5e8fa760ab40fbd461702b3641a08122f09d1366ac645c36c6 | Separate Admin Console |
| 11-knowledge-journey.png dca9c868fb80ffef5f1b7bb18e7728be4ec21f2273256fc4fceda6b44d8a084d | Material-to-memory steps |
| 12-review-center.png 674ab1323785972313446091f0778f42a73af8b564aca5d77cdeb48296228d5a | Automation Review Center |
| 13-chronicle.png 99e6f21487244aedc9f13a72b04b92ec6b861ad93d09191913151edacb4c84ae | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
