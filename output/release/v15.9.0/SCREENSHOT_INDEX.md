# v15.9.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-14T09:43:57.096Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `25ad2ea5d09fcf283aefbba67f4c1dc82e1c7db8c106618a9a934b464c8ffbc3`
- asset-manifest.mtime: `2026-12-14T09:43:23.277Z`
- asset-manifest.bytes: 5933
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-12-06T13:49:23.591Z`
- mock-server.bytes: 108153
- mock-server.files: 12

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 03af7e1f344d481dc504fed4913cbad5b2a90ef5595ff946665dd565b5386215 | Login |
| 02-recommended-models.png 500b659794cbff592a61bec4d4fa425605ffaf9afd1c04e4dc33d80e9525da19 | Recommended Models |
| 03-install-load-progress.png 2e68e12766e713e55ff6e777121b53f7d0b2917bf85cfbc55b7a2e756b9cef0f | Install & Load progress |
| 04-brain-chat-home.png 17eaef7929cfaed8effde6f7d2782569cd18329bfb8a56cd6974166e248fb44d | Brain Chat home |
| 05-memory-graph.png c9543402faf90ff5200a0292292f9358838af20fed889407694b918ca411c724 | Memory Graph |
| 06-capture.png 9ee625a6c166d522f677a0d529569197b142a930aa90d79d22e14aecde635333 | Add Sources |
| 07-model-library.png 512826d5380c0fbeffa8ce382b9804dd076f1912d8c16430997e9ae39029eb5c | Model Library |
| 08-system.png 93b37cfebc77e9843aeb87c6949f30752edfb71e2c0a58e0b2c9b613f249dba1 | System |
| 09-automation-runs.png 04dd69ec2d3a04a3a5fb4c791c82a468574895b06af1195c5e95b6cbd3bd67bc | Automation runs, named and status-spoken |
| 10-admin-console.png db830494a38deb5e8fa760ab40fbd461702b3641a08122f09d1366ac645c36c6 | Separate Admin Console |
| 11-knowledge-journey.png dca9c868fb80ffef5f1b7bb18e7728be4ec21f2273256fc4fceda6b44d8a084d | Material-to-memory steps |
| 12-review-center.png 4cfce6aa051f9e4878738c554e69e87352b6f4884bc904f2f30dee8f46d5a379 | Automation Review Center |
| 13-chronicle.png 99e6f21487244aedc9f13a72b04b92ec6b861ad93d09191913151edacb4c84ae | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
