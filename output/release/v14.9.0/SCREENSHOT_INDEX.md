# v14.9.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-11-29T07:09:56.237Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `9c304e78ba1cb4b71d345357961a9eb2fd3d3749fbba8cf1ad8496ff8a09a341`
- asset-manifest.mtime: `2026-11-29T07:09:08.264Z`
- asset-manifest.bytes: 5891
- mock-server.sha256: `2c5ec089d5671ceb90d59cf57e1d59df423a8167b60dadcaaf56fc667c55a7f2`
- mock-server.mtime: `2026-11-29T06:43:35.050Z`
- mock-server.bytes: 101160
- mock-server.files: 11

## Screenshots

| File | Flow |
| --- | --- |
| [01-login.png](screenshots/01-login.png) | Login |
| [02-recommended-models.png](screenshots/02-recommended-models.png) | Recommended Models |
| [03-install-load-progress.png](screenshots/03-install-load-progress.png) | Install & Load progress |
| [04-brain-chat-home.png](screenshots/04-brain-chat-home.png) | Brain Chat home |
| [05-memory-graph.png](screenshots/05-memory-graph.png) | Memory Graph |
| [06-capture.png](screenshots/06-capture.png) | Add Sources |
| [07-model-library.png](screenshots/07-model-library.png) | Model Library |
| [08-system.png](screenshots/08-system.png) | System |
| [09-automation-runs.png](screenshots/09-automation-runs.png) | Automation runs, named and status-spoken |
| [10-admin-console.png](screenshots/10-admin-console.png) | Separate Admin Console |
| [11-knowledge-journey.png](screenshots/11-knowledge-journey.png) | Material-to-memory steps |
| [12-review-center.png](screenshots/12-review-center.png) | Automation Review Center |
| [13-chronicle.png](screenshots/13-chronicle.png) | Brain Chronicle — growth, activity, one day's story |

## Motion Evidence

- [v14.9.0-living-brain-walkthrough.webm](videos/v14.9.0-living-brain-walkthrough.webm)
- [v14.9.0-living-brain-walkthrough.gif](gifs/v14.9.0-living-brain-walkthrough.gif)
