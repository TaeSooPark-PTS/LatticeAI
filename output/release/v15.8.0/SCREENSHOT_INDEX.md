# v15.8.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-13T11:03:20.639Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `0cfbaa4329f4d9338d0790bd18e9cbeff5f4a0d46b5cbd7f387d5810d73c7b2e`
- asset-manifest.mtime: `2026-12-13T11:00:33.907Z`
- asset-manifest.bytes: 5933
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-12-06T13:49:23.591Z`
- mock-server.bytes: 108153
- mock-server.files: 12

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 04380fd19902138705dd5d833cc073e433937ef763ad16842f018fb9caec3887 | Login |
| 02-recommended-models.png 6787c699970dec954a61da9d0ae479975e2eb7a92548e79d6eb6badf6df22d94 | Recommended Models |
| 03-install-load-progress.png 8ce8e98e16d6e7525d63e56ab84342f5d176beb6f57034d1e9ff6c5c840dc492 | Install & Load progress |
| 04-brain-chat-home.png af47dde40722205ba81b5f8d3e8b577a04d15d916024a591a3f8d58d86ce7a5f | Brain Chat home |
| 05-memory-graph.png 5b4173bcd67aaa45a2f608ea51c6fd7df24c8b466fcd10117f89d03fd582b852 | Memory Graph |
| 06-capture.png 9ee625a6c166d522f677a0d529569197b142a930aa90d79d22e14aecde635333 | Add Sources |
| 07-model-library.png 7c615ee7dee7233cd5aa29aef9b80049df5258380fab71f9033265707cc3855f | Model Library |
| 08-system.png f53fc86162f2ae5807bf2b26fe97621f029b976a946cedc52fba7cecca887920 | System |
| 09-automation-runs.png 1e1bd0db5292139470942b77f9ed198694eab0e25996caa97a28c891003e3b71 | Automation runs, named and status-spoken |
| 10-admin-console.png db830494a38deb5e8fa760ab40fbd461702b3641a08122f09d1366ac645c36c6 | Separate Admin Console |
| 11-knowledge-journey.png dca9c868fb80ffef5f1b7bb18e7728be4ec21f2273256fc4fceda6b44d8a084d | Material-to-memory steps |
| 12-review-center.png f8a724831c78b7338d005ca8d34b88f208686362e7296f85406d938abb58ad81 | Automation Review Center |
| 13-chronicle.png 9db5d9d68b00dd5c7e552de1a1a12ee2813aaa57b61e82b9e92bea1ba6d1209a | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
