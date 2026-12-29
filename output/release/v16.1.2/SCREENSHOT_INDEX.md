# v16.1.2 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-28T23:58:53.093Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `cd7e0c7c4ecc02f215d5b49552cd47ae059d72cc65907e8d4031db39455b0567`
- asset-manifest.mtime: `2026-12-28T21:57:22.145Z`
- asset-manifest.bytes: 11769
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T12:07:55.903Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png 06996ee44b3948b6b2247290f578ab99d245393439b09f6734f3c4c479da24c8 | Login |
| 02-recommended-models.png 3558cb8047629689020d660feb6ab72331f6ca3ada0f564ee5c0c22e91052330 | Recommended Models |
| 03-install-load-progress.png f5e241d397dac1affc20a1cff2172b7f380a062b75e5ee365d72c971db92c69f | Install & Load progress |
| 04-brain-chat-home.png 6f6ea791da326c6b98fdddae7865ffda11ef1d7902c54767fcecf6c26a4141bf | Brain Chat home |
| 05-memory-graph.png 834f1842972a2937af37bf81dc1f4e1b595579f7c02d1c02ea0621c2a3145b2c | Memory Graph |
| 06-capture.png fe97b35e3126585e0f94ff743c1d196b7e27f99ab666826a5988db265bdbe7ae | Add Sources |
| 07-model-library.png 4bcbdb060f145c508eb2b2ccc3c18ab41e12b7ef9a15e9cf97632cb7c9988838 | Model Library |
| 08-system.png 7c882e26fcdde70f0a5af9f6d259033f1eeddb55c7a699bf96a7f3467a2eadcc | System |
| 09-automation-runs.png 6a7874b6e4d8dc79760eaadee86e167a69dd2b6e5866730ca1207e9cea350ee4 | Automation runs, named and status-spoken |
| 10-admin-console.png afe7368b791d4d5e21e40a5901dd4161e09f36c36b8cce126ee2aa7329cf258a | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png b5f936f4efe8e1ef0ab49cd2ae5ac1218b5b67978bf15356ccbf0401bd52b89d | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
