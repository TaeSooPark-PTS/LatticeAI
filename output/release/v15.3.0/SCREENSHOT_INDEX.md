# v15.3.0 Release Evidence

Captured from the built React/Vite app served by the release visual API on 2026-12-01T13:23:04.545Z.

## Build Binding

Evidence is only trustworthy while this fingerprint matches
`static/app/asset-manifest.json` **and** the mock API surface
(`tests/visual/mock_server.cjs + tests/visual/mock_server/*.cjs`).
A later `build:assets` or mock-server edit without recapture invalidates the
screenshots even when their mtimes look fresh.

- asset-manifest.sha256: `c34714cb5323958c705e11c2a4b6455b14ec3646c35fd5b468580a0281727c46`
- asset-manifest.mtime: `2026-12-02T05:07:37.966Z`
- asset-manifest.bytes: 5551
- mock-server.sha256: `fa23065ad123c24547fc51ec0329a2adb320e983d1808868f995221a90bd3fa8`
- mock-server.mtime: `2026-11-29T12:07:09.365Z`
- mock-server.bytes: 108153
- mock-server.files: 12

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

- [v15.3.0-living-brain-walkthrough.webm](videos/v15.3.0-living-brain-walkthrough.webm)
- [v15.3.0-living-brain-walkthrough.gif](gifs/v15.3.0-living-brain-walkthrough.gif)
