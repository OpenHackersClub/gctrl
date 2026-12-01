# gctrl Desktop — GPUI Implementation

> [!info] Status: Implemented; the Electron sources leave the repo with the cutover slice ([#258](https://github.com/OpenHackersClub/gctrl/issues/258))
> Architecture: [gctrl-desktop-gpui.md](../../architecture/apps/gctrl-desktop-gpui.md). Decision: [adr-desktop-gpui.md](../../architecture/apps/adr-desktop-gpui.md). Slices: [ROADMAP § Desktop on GPUI](../../gctrl/ROADMAP.md#desktop-on-gpui--in-progress).

## Project Layout

The app is one Rust crate, `gctrl-desktop`, at `apps/gctrl-desktop/native/`. It is its own Cargo workspace: the kernel workspace and its CI do not build it, because GPUI needs full Xcode and Metal.

```
apps/gctrl-desktop/native/
├── Cargo.toml
├── rust-toolchain.toml       # Rust 1.100.1; gpui-pre 0.3.15 needs 1.98 or later
├── Info.plist                # bundle template: identifier, scheme, version
├── entitlements.plist        # hardened runtime, no JIT entitlements
├── assets/                   # status-item template icon
├── scripts/bundle.sh         # universal2 build, signing, notarization, DMG, feed zip
├── src/
│   ├── app.rs                # launch, globals, quit
│   ├── shell/                # windows, menus, routes, toasts
│   │   ├── route.rs          # path grammar shared with the SPA
│   │   ├── windows.rs        # most-recently-focused registry, activation policy
│   │   ├── workspace.rs      # one window: sidebar, page, Nav
│   │   ├── menus.rs
│   │   └── toast.rs
│   ├── kernel/
│   │   ├── client.rs         # KernelClient trait + ureq implementation
│   │   ├── api/              # one typed function per route and its wire types, by area
│   │   ├── fake.rs           # FakeKernel for tests
│   │   ├── sse.rs            # SSE reader with Last-Event-ID resume
│   │   └── sidecar.rs        # singleton check, spawn, backoff, stop
│   ├── platform/
│   │   ├── status_item.rs    # NSStatusItem + prevent-sleep menu
│   │   ├── url_scheme.rs     # gctrl:// allowlist and dispatch
│   │   ├── login_item.rs     # SMAppService, register once
│   │   ├── vault.rs          # vault-config.json, folder picker
│   │   ├── power.rs          # IOPMAssertion fallback
│   │   └── updater.rs        # signed-zip feed
│   ├── views/                # one module per route (see § Views)
│   ├── ui/                   # theme and shared building blocks
│   └── testing.rs            # view-test window with FakeKernel
└── tests/                    # contract tests against recorded kernel JSON
```

## Dependencies

| Crate | Version | Use |
| --- | --- | --- |
| `gpui-kit` | `=0.12.0` | GPUI (`gpui-pre` 0.3.15), `gpui-component` 0.12 and the Lucide icon assets, pinned together. Components: input, textarea, table, virtual list, select, dialog, sheet, popover, tabs, scroll, Markdown text view, chart, theme, notifications. The app does not depend on crates.io `gpui` 0.2.2. |
| `tray-icon` | `0.27` | NSStatusItem; GPUI has no status-item API |
| `muda` | `0.22` | The status item's NSMenu and its click events |
| `ureq` | `3` | Blocking HTTP and SSE reads on the GPUI background executor; no Tokio runtime |
| `serde`, `serde_json` | `1` | Wire types |
| `objc2-service-management` | `0.3` | `SMAppService` Login Item |
| `objc2-io-kit`, `objc2-core-foundation` | `0.3` | `IOPMAssertionCreateWithName` power fallback |
| `png` | `0.18` | Decodes the status-item icon |
| `sha2` | `0.10` | Checks update downloads |
| `regex`, `chrono`, `futures`, `libc`, `log` | — | Route and URL patterns, timestamps, channels, signals, logging |

`gpui-pre` 0.3.15 provides `set_activation_policy`, `show_system_notification`, `set_menus`, `set_dock_menu`, `on_open_urls`, `on_reopen`, `prompt_for_paths`, `QuitMode::Explicit` and AccessKit integration. `gpui-kit` moves GPUI, `gpui-base`, `gpui-component` and the assets together, so an upgrade is one version bump in one PR.

`tray-icon` and `muda` deliver menu events while GPUI owns the `NSApplication` run loop: the `muda` event handler sends each clicked item's id over a channel, and a task on the GPUI foreground executor reads it.

## Launch Sequence

The app must show a window or the status item within 1 s of launch, before the kernel is ready. Views render a "kernel starting" state until the first successful request.

```mermaid
sequenceDiagram
  autonumber
  participant OS as macOS
  box rgba(37,99,235,0.15) App process
    participant S as App shell
    participant P as Sidecar supervisor
    participant V as Views
  end
  box rgba(156,163,175,0.15) Kernel
    participant K as gctrl-kernel
  end
  OS->>S: launch (or gctrl:// URL)
  S->>S: status item, menus, vault choice
  S->>V: open window at route
  S->>P: start
  P->>K: GET /health (1 s timeout)
  alt kernel answers
    P-->>S: external kernel, do not spawn
  else no answer
    P->>K: spawn Contents/Resources/kernel/gctrl-kernel
    rect rgba(217,119,6,0.15)
      K-->>P: exit (unexpected)
      P->>K: respawn after 1, 2, 5, 15, 60 s
    end
  end
  V->>K: first view request
  K-->>V: data, view renders
```

## Kernel Client

1. `KernelClient` is a trait with one transport method, `send(Request)`, and `stream` for SSE. `kernel/api/<area>.rs` holds one typed function per kernel route the views call, with that route's wire types. Views call those functions through the `Kernel` global; tests install `FakeKernel` in its place.
2. The base URL is `http://127.0.0.1:4318`. `GCTRL_KERNEL_URL` overrides it in dev builds only.
3. Each request runs on the background executor and delivers its result to the owning entity on the foreground executor.
4. The connect timeout is 2 s. The read timeout is 10 s, except `GET /api/agents`, which is 30 s, because the kernel scans transcripts on a cold index.
5. If a request fails, the view keeps its last good data and shows a toast for 4 s with the kernel's error text, with any `NNN: ` status prefix removed.
6. `GET /api/sessions/stream` and `GET /api/sessions/{id}/stream` are read as SSE. On disconnect the reader reconnects after 1 s with `Last-Event-ID`. On a `replay_gap` event the view refetches its list.
7. Polling stops while no window shows the view, and restarts on the next show.

## Routes

`shell/route.rs` parses the same paths as `apps/gctrl-board/web/src/hooks/useRoute.ts`, and its tests port `useRoute.test.ts` case for case.

| Path | Route |
| --- | --- |
| `/`, `/projects/:key`, `/projects/:key/gantt` | Issue board (kanban or Gantt) |
| `/agents` | Agents board |
| `/agents/new` | New agent |
| `/analytics`, `/analytics/:tab`, `/analytics/sessions/:id` | Analytics |
| `/schedule`, `/schedule/:name`, `/schedule/:name/runs/:id` | Schedule |
| `/settings/macos-spaces` | Settings |
| `/inbox`, `/inbox/:id` | Agents board |
| anything else | Issue board, no project |

The first window opens at `/agents`, or at the path given with `--route`. Every window holds one route. `File → New Window` (`⌘N`) and the project selector's open-in-window action open a window at a route. `gctrl://inbox/...` links route into the most recently focused window. Lane links (PRs, issues) open in the default browser.

## Views

Each view must reach parity with the SPA component named in the reference column before the cutover slice merges. Parity means the same kernel calls, the same columns, filters and actions, and the same empty and error states; it does not require pixel identity.

| View | Reference | Requirements |
| --- | --- | --- |
| Issue board | `KanbanBoard`, `IssueCard`, `ProjectSelector`, `IssueDetailPanel`, `CreateIssueDialog`, auto-dispatch in `App.tsx` | Dragging a card to another column calls `issues.move`; on error the card returns to its column. A move runs the auto-dispatch sequence in `App.tsx` (`team.recommend`, `team.render`, `issues.assign`, prompt comment) under the same conditions. |
| Gantt | `GanttBoard` | Dragging a bar calls `issues.schedule` with whole-day dates. Unscheduled issues list in a tray; dropping one on the axis calls `issues.schedule`. |
| Agents board | `AgentsPage`, `AgentRunCard`, `AgentDetailPane`, `GatherDialog`, `ProjectFilter`, `LaneLinks` | Column rules match `lib/agent-lanes.ts`, including Needs you from pending inbox requests and `blocked`/`handoff` session maps. Clicking a card calls `agents.open`. Approve buttons call `agents.approve`. Multi-select feeds `agents.gather`. Cards render with `uniform_list` when a lane holds more than 200 runs. |
| Analytics | `AnalyticsPage` | Five tabs: Overview (KPIs, cost table), Sessions (list, detail with prompts and span tree, live stream), Usage (network panel), Evals (rules, score lookup), Contributions (sync status). Session and prompt lists are virtualized. |
| New agent | `NewAgentPage` | Filterable project list (arrow keys move the selection, Enter moves to the prompt), harness choice, prompt textarea; `⌘↩` or Start calls `POST /api/agents`. The last project and harness persist in `new-agent.json` in the app's data directory. |
| Schedule | `SchedulePage` | KPI strip, status grid, routine cards with a sparkline of the last 30 runs within 30 days, detail drawer, run rows; run now, enable and disable call `schedules.*`. |
| Settings | `MacosSpacesPage` | Accessibility state with a prompt button, capability rows, Space list with rename and switch. |

Text entry (issue title and body, comments, filters, Space names) uses the `gpui-component` input. Issue bodies and comments render with its Markdown view.

## Platform Adapters

### Status item

1. The menu has, in order: an "Awake for <label>" header when a timed window is active, "Keep Mac awake" (checkbox), "Awake for 1 hour", "Awake for 4 hours", a separator, "Open gctrl", "Quit gctrl". The order and labels match `apps/gctrl-desktop/src/main/tray-menu.ts`, and the menu-builder tests port its tests.
2. The tooltip is "gctrl — keeping your Mac awake" when awake and "gctrl — Mac can sleep" otherwise.
3. The adapter reads `GET /api/macos/power` at launch, after every menu action, and every 30 s.
4. If the kernel reports `supported: false`, the adapter holds a `kIOPMAssertionTypeNoDisplaySleep` assertion itself, and the menu starts with a disabled item "Kernel power unavailable — using app fallback".

### Windows and activation

1. Closing the last window must not quit the app. The app switches to the `Accessory` activation policy, so it leaves the Dock and keeps the status item.
2. Opening a window switches the policy to `Regular` and activates the app.
3. "Quit gctrl" in the status item or `⌘Q` stops the sidecar it spawned (SIGTERM, then SIGKILL after 5 s) and exits.

### `gctrl://` scheme

`platform/url_scheme.rs` ports the regular expressions in `apps/gctrl-desktop/src/main/url-handler.ts` unchanged, and its tests port `url-handler.test.ts`. Rejected shapes: a query string, a fragment, NUL, CR or LF, more than 512 bytes, or any path not in the allowlist. Focus URLs `POST /api/comm/focus`; inbox URLs open `/agents`.

### Login Item and vault

The app keeps its own state in `~/Library/Application Support/gctrl-desktop/`, the Electron build's `userData` directory, so an upgrade finds the operator's choices. The kernel's data stays in `~/Library/Application Support/gctrl/`.

1. On first launch from `/Applications` or `~/Applications`, the app registers itself with `SMAppService.mainApp` and writes the marker file `login-item-registered` to its state directory. If the marker exists, the app must not register again. A bundle anywhere else, such as a build in `dist/`, never registers.
2. The vault matters only when the app spawns the bundled kernel. It is `GCTRL_BOARD_DIR` when set; otherwise the stored path in `vault-config.json` in the state directory; otherwise the result of a folder picker, stored for the next launch. The JSON shape matches the Electron build's `vault-config.ts`, so an Electron install upgrades without asking again. When another kernel answers `/health`, no picker appears.

### Updates

Updates come from a feed of signed `.zip` releases. Sparkle 2 is not used: it adds an Objective-C framework and its own update UI, and the feed needs only `codesign` checks.

1. A packaged build reads `https://updates.gctrl.dev/mac/latest.json` (`{version, url, sha256}`) at launch and every 4 h. Dev builds and `GCTRL_UPDATES=0` never check.
2. A higher `major.minor.patch` is downloaded over HTTPS, its SHA-256 compared with the feed's, and the zip extracted with `ditto`.
3. The extracted bundle must pass `codesign --verify --deep --strict` and satisfy the running app's designated requirement, so only a bundle from the same Developer ID installs. An ad-hoc signed app has no stable requirement and installs no updates.
4. The verified bundle replaces the installed one after the app quits.

## Packaging

1. The bundle identifier, product name and `gctrl` URL scheme equal the Electron build's `appId`, `productName` and protocol in `apps/gctrl-desktop/package.json`. Keeping the identifier keeps the operator's Login Item, URL-handler registration and privacy grants across the upgrade.
2. The app binary and the kernel are universal2 (arm64 and x86_64, fused with `lipo`). The kernel stays at `Contents/Resources/kernel/gctrl-kernel` and is signed separately before the bundle.
3. The hardened runtime is on. The app requests no `allow-jit` or `allow-unsigned-executable-memory` entitlement.
4. Release builds compile Metal shaders at build time; the `runtime_shaders` feature is for dev builds only, because it compiles shaders on every launch. Build machines need the Metal Toolchain (`xcodebuild -downloadComponent MetalToolchain`).
5. Signing and notarization use `codesign` and `xcrun notarytool` with the credentials described in [desktop-electron.md § Code Signing and Notarization](desktop-electron.md#code-signing-and-notarization). Without `GCTRL_SIGN_IDENTITY` the bundle is signed ad hoc and not notarized. The DMG is built with `hdiutil`.
6. `scripts/bundle.sh` runs the whole sequence and writes `dist/gctrl.app`, the DMG, and the feed's zip and `latest.json`. It reads the bundle identifier from the Electron build's `package.json` at build time.

## Testing

| Layer | Tool | Covers |
| --- | --- | --- |
| Pure logic | `cargo test` | Route parser, URL allowlist, status-item menu builder, sidecar backoff schedule, lane and column rules. Each ports the matching TypeScript test file. |
| Views | `#[gpui::test]` with `TestAppContext` and `FakeKernel` | Each view's empty, loaded and error states; drag and drop; dialogs; toasts |
| Contract | `cargo test --test contract` | Wire types deserialize recorded responses from a kernel built at the same commit |
| Performance | `apps/gctrl-desktop/bench/ui-runtime/` | The budgets below |

## Performance Budgets

The release build accepts `--bench-fixture <file.json>` when compiled with the `bench` feature: the agents view then reads runs from the file instead of the kernel and prints the `READY` and `UPDATES` lines that `apps/gctrl-desktop/bench/ui-runtime/run.py` reads. Production builds do not include the feature.

Each budget holds on the release build with a 500-run fixture, measured as the median of 5 cold starts on Apple silicon. Each sits 20–40 % above the minimal GPUI app's result in [adr-desktop-gpui.md § Benchmark](../../architecture/apps/adr-desktop-gpui.md#benchmark), to leave room for the real views. The launch and memory budgets stay below the minimal Electron app; the refresh and idle-CPU budgets do not, because Electron matches or beats GPUI on those.

| Metric | Budget | gctrl, measured | Minimal GPUI app | Minimal Electron app |
| --- | --- | --- | --- | --- |
| Launch to first painted agents board | ≤ 450 ms | 427 ms | 350 ms | 580 ms |
| Memory, all app processes, window open, 5 s after paint | ≤ 100 MB | 55 MB | 72 MB | 140 MB |
| Memory, window closed, 5 s after close | ≤ 70 MB | 55 MB | 54 MB | 89 MB |
| Refresh of the whole board, p95 | ≤ 50 ms | 21 ms | 40 ms | 37 ms |
| Idle CPU, window open, 20 s, no kernel traffic | ≤ 0.6 % of one core | 0.05 % | 0.5 % | 0.2 % |
| Idle CPU, window closed | ≤ 0.1 % of one core | 0.0 % | 0.0 % | 0.0 % |
| Process count | 1, plus the sidecar when spawned | 1 | 1 | 4 |

The measured column is `run.py --target gctrl-gpui` on the release build with the `bench` feature (`bench/ui-runtime/results/gctrl-gpui-n500*.json`). Three things hold the numbers:

1. The agents board renders its lanes through GPUI's `list`, which lays out only the lanes in view, so the first frame and the window's memory do not grow with the board.
2. The theme names its UI and monospace families before `gpui_kit::init`, which keeps `gpui-component` from enumerating every installed font at launch.
3. The status item is created after the first frame, and a second after the last window closes the app returns free malloc pages with `malloc_zone_pressure_relief`.

While frames render back to back (the first load, or a poll that changes the board), the footprint also counts about 420 MB of window-sized GPU surfaces that Metal holds for drawing. The minimal GPUI app shows the same amount under the same load. It returns within about a second of the last frame, so the memory budgets are taken 5 s after paint.

## Out of Scope

- The inbox view ([gctrl-inbox.md](../../architecture/apps/gctrl-inbox.md) is deprecated).
- Windows and Linux builds. GPUI supports both, but the platform adapters are macOS-only.
- An embedded web view. No desktop view loads HTML.
