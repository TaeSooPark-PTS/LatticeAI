# v16.1.1 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-27T03:24:42.376Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `4aecb8f5f4776632fafd3304a3a2610cf993bedef83351ec7d2eb00811e1b484`
- asset-manifest.mtime: `2026-12-27T03:24:01.217Z`
- asset-manifest.bytes: 11680
- mock-server.sha256: `36c8ef21aefacba31cb19fde52f88d6e8e8fb90a702f735f467fd23c96f74d24`
- mock-server.mtime: `2026-12-27T03:06:39.623Z`
- mock-server.bytes: 112523
- mock-server.files: 13

## Screenshots

Run `npm run release:evidence` after building the release tag to regenerate local screenshots. The index records SHA-256 digests of the original capture.

| File | Flow |
| --- | --- |
| 01-login.png b08e047be5d97704ae453f56c0230241d1205c84dad9597bc88e6f998d4c2225 | Login |
| 02-recommended-models.png ec3d8033d53415cb8927a154d4a467cab3956f39c3692837a25a7334cbc9c2b3 | Recommended Models |
| 03-install-load-progress.png e6665fff5859504c83b1b8aaace7d4b66b55fc782773040a4422242de0382d64 | Install & Load progress |
| 04-brain-chat-home.png 6aa015bb36b886e1cc31a7f1b1ff9d947af961eedb57238940417042f8ee540a | Brain Chat home |
| 05-memory-graph.png 071d0b2c9165bca885eddefb94fc43a4b8fdadd443b4749a568354a56f239f4e | Memory Graph |
| 06-capture.png d8cb3cc4c42ba9dab9731f03f4250981be7b57ebf92e148fae982ece77e19554 | Add Sources |
| 07-model-library.png 7196fdb7970acf1e8c46a35c91ce4365abd30cd9b4770db53bfaed5432bf41f6 | Model Library |
| 08-system.png f0149e62a9f4953f0e92cbe501377479ae9d054a34a7f1cb5d21df5c411f9c13 | System |
| 09-automation-runs.png df03ff53e12f4f55c55cff8fccdf46331c978d989b624126aa06b918fc79ef27 | Automation runs, named and status-spoken |
| 10-admin-console.png 5a907fa7e9ee155fa362fe564795a800fd16488e3e83abee76037207599b3e11 | Separate Admin Console |
| 11-knowledge-journey.png 4d9566e94fbba2cf149245ce6a71af8c6f6428a8312f542f4f647789a373e254 | Material-to-memory steps |
| 12-review-center.png 4f48655bb532006700168d348275ec724599c200cd3162399b3121d42bc643bf | Automation Review Center |
| 13-chronicle.png 5076a48caf7c0dead180ca261b394caeb4e822de3d04e954ee9bd642dfa8ca46 | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

The walkthrough video and GIF are written to `videos/` and `gifs/` next to this index for local review. They are not committed; regenerate them with `npm run release:evidence` from the release tag.
