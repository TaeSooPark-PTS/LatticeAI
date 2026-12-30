# v16.1.3 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-30T06:22:14.526Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `477ea2b1bf7bde90f8eb9ad6f754f3b2b9da73e7a37cabef1cf434e9b66ab021`
- asset-manifest.mtime: `2026-12-30T06:21:45.282Z`
- asset-manifest.bytes: 11769
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-20T12:07:55.903Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png a857e928fc1acfa85dfd6bbff5f7bb2082f6a17b6553ed4bb90a7ff739fcb1ac | Login |
| 02-recommended-models.png 46ed8d5bbcfbabe3ea48f5e57188f8219f969e8c946f8c1a04a28f9b461d9e72 | Recommended Models |
| 03-install-load-progress.png b739e53696a85acd867869b2ff99b38d0040528217d68e44d3d4ee3696fc1c82 | Install & Load progress |
| 04-brain-chat-home.png 35cecee62ceb2e1436da761706b3885beac7a7d92f6b6663d06376b287a6e572 | Brain Chat home |
| 05-memory-graph.png d6166ccca001756994f36f27fdda6ec66f6804c2ec2aebea7682773eaf2192e2 | Memory Graph |
| 06-capture.png cf8f8688be6187699d9e20eb9660b8507bf41307a3052f7048293535fa6caf24 | Add Sources |
| 07-model-library.png d39307dfb08665b52ec84e6cfcaae8dd588849b338159f404bb79431a2b34ccc | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png ae712c01dde3bd1129b7933916856de931d761d009dd3bdae71c67d20c0d47ee | Automation runs, named and status-spoken |
| 10-admin-console.png afe7368b791d4d5e21e40a5901dd4161e09f36c36b8cce126ee2aa7329cf258a | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png a4ddd7b1e768f631419fe77f6077b28a5d4567b1253ccd597528984ca2e415a3 | Automation Review Center |
| 13-chronicle.png 53eae2366f664dd3b17aa783eb40edb06c534ab2aa3969b4c47e5abfcb3f4059 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
