# gctrl Desktop — GPUI Implementation

> [!info] Status: Proposed
> Architecture: [gctrl-desktop-gpui.md](../../architecture/apps/gctrl-desktop-gpui.md). Decision: [adr-desktop-gpui.md](../../architecture/apps/adr-desktop-gpui.md). Slices: [ROADMAP § Desktop on GPUI](../../gctrl/ROADMAP.md#desktop-on-gpui--planned).

## Project Layout

The app is one Rust crate, `gctrl-desktop`, at `apps/gctrl-desktop/native/`. It is its own Cargo workspace: the kernel workspace and its CI do not build it, because GPUI needs full Xcode and Metal.

```
apps/gctrl-desktop/native/
├── Cargo.toml
├── Info.plist                # bundle template: scheme, LSUIElement, version
├── entitlements.plist        # hardened runtime, no JIT entitlements
├── src/
│   ├── main.rs               # Application setup, globals, first window
│   ├── shell/                # windows, menus, routes, toasts
│   │   ├── route.rs          # path grammar shared with the SPA
│   │   └── windows.rs        # most-recently-focused registry
│   ├── kernel/
│   │   ├── client.rs         # KernelClient trait + ureq implementation
│   │   ├── types.rs          # wire types for every route the views call
│   │   ├── sse.rs            # SSE reader with Last-Event-ID resume
│   │   └── sidecar.rs        # singleton check, spawn, backoff, stop
│   ├── platform/
│   │   ├── status_item.rs    # NSStatusItem + prevent-sleep menu
│   │   ├── url_scheme.rs     # gctrl:// allowlist and dispatch
│   │   ├── login_item.rs     # SMAppService, register once
│   │   ├── vault.rs          # vault-config.json, folder picker
│   │   ├── power.rs          # IOPMAssertion fallback
│   │   └── updater.rs
│   ├── views/                # one module per route (see § Views)
│   └── ui/                   # theme, card, badge, kpi, pill, table wrappers
└── tests/                    # contract tests against recorded kernel JSON
```

## Dependencies

| Crate | Version | Use |
| --- | --- | --- |
| `gpui-component` | `=0.11.0` | Components: input, table, virtual list, select, dialog, popover, tabs, tree, scroll, Markdown text view, chart, theme. It pins `gpui-pre =0.3.14`, so the app uses that GPUI snapshot and does not depend on crates.io `gpui` 0.2.2. |
| `tray-icon` | `0.27` | NSStatusItem; GPUI has no status-item API |
| `muda` | `0.22` | The status item's NSMenu and its click events |
| `ureq` | `3` | Blocking HTTP and SSE reads on the GPUI background executor; no Tokio runtime |
| `serde`, `serde_json` | `1` | Wire types |
| `objc2-service-management` | `0.3` | `SMAppService` Login Item |
| `objc2-io-kit` | `0.3` | `IOPMAssertionCreateWithName` power fallback |

`gpui-pre` 0.3.14 provides `set_activation_policy`, `show_system_notification`, `set_menus`, `set_dock_menu`, `on_open_urls`, `register_url_scheme`, `prompt_for_paths` and AccessKit integration. A version bump of `gpui-component` must move `gpui-pre` with it; the two are upgraded together in one PR.

TODO(desktop): confirm that `tray-icon` and `muda` deliver menu events while GPUI owns the `NSApplication` run loop. The foundation slice ([#250](https://github.com/OpenHackersClub/gctrl/issues/250)) must not merge until this works; if it fails, `status_item.rs` builds the NSStatusItem and NSMenu directly with `objc2-app-kit`.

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

1. `KernelClient` is a trait with one method per kernel route the views call. Views depend on the trait; tests inject `FakeKernel`.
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
| `/analytics`, `/analytics/:tab`, `/analytics/sessions/:id` | Analytics |
| `/schedule`, `/schedule/:name`, `/schedule/:name/runs/:id` | Schedule |
| `/settings/macos-spaces` | Settings |
| `/inbox`, `/inbox/:id` | Agents board |
| anything else | Issue board, no project |

Every window holds one route. `File → New Window` (`⌘N`) and the project selector's open-in-window action open a window at a route. `gctrl://inbox/...` links route into the most recently focused window. Lane links (PRs, issues) open in the default browser.

## Views

Each view must reach parity with the SPA component named in the reference column before the cutover slice merges. Parity means the same kernel calls, the same columns, filters and actions, and the same empty and error states; it does not require pixel identity.

| View | Reference | Requirements |
| --- | --- | --- |
| Issue board | `KanbanBoard`, `IssueCard`, `ProjectSelector`, `IssueDetailPanel`, `CreateIssueDialog`, auto-dispatch in `App.tsx` | Dragging a card to another column calls `issues.move`; on error the card returns to its column. A move runs the auto-dispatch sequence in `App.tsx` (`team.recommend`, `team.render`, `issues.assign`, prompt comment) under the same conditions. |
| Gantt | `GanttBoard` | Dragging a bar calls `issues.schedule` with whole-day dates. Unscheduled issues list in a tray; dropping one on the axis calls `issues.schedule`. |
| Agents board | `AgentsPage`, `AgentRunCard`, `AgentDetailPane`, `GatherDialog`, `ProjectFilter`, `LaneLinks` | Column rules match `lib/agent-lanes.ts`, including Needs you from pending inbox requests and `blocked`/`handoff` session maps. Clicking a card calls `agents.open`. Approve buttons call `agents.approve`. Multi-select feeds `agents.gather`. Cards render with `uniform_list` when a lane holds more than 200 runs. |
| Analytics | `AnalyticsPage` | Five tabs: Overview (KPIs, cost table), Sessions (list, detail with prompts and span tree, live stream), Usage (network panel), Evals (rules, score lookup), Contributions (sync status). Session and prompt lists are virtualized. |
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

1. On first launch the app registers itself with `SMAppService.mainApp` and writes a marker file to `~/Library/Application Support/gctrl/`. If the marker exists, the app must not register again.
2. The vault choice is `GCTRL_BOARD_DIR` when set; otherwise the stored path in `~/Library/Application Support/gctrl/vault-config.json`; otherwise the result of a folder picker on first launch. The JSON shape matches `apps/gctrl-desktop/src/main/vault-config.ts`, so an Electron install upgrades without asking again.

### Updates

The updater checks at launch and every 4 h; dev builds never check. TODO(desktop): choose between Sparkle 2 and a feed of signed `.zip` releases verified with `SecStaticCodeCheckValidity` before relaunch. The packaging slice ([#257](https://github.com/OpenHackersClub/gctrl/issues/257)) decides.

## Packaging

1. The bundle identifier, product name and `gctrl` URL scheme equal the Electron build's `appId`, `productName` and protocol in `apps/gctrl-desktop/package.json`. Keeping the identifier keeps the operator's Login Item, URL-handler registration and privacy grants across the upgrade.
2. The app binary and the kernel are universal2 (arm64 and x86_64, fused with `lipo`). The kernel stays at `Contents/Resources/kernel/gctrl-kernel` and is signed separately before the bundle.
3. The hardened runtime is on. The app requests no `allow-jit` or `allow-unsigned-executable-memory` entitlement.
4. Release builds compile Metal shaders at build time; the `runtime_shaders` feature is for dev builds only, because it compiles shaders on every launch. Build machines need the Metal Toolchain (`xcodebuild -downloadComponent MetalToolchain`).
5. Signing and notarization use `codesign` and `xcrun notarytool` with the credentials described in [desktop-electron.md § Code Signing and Notarization](desktop-electron.md#code-signing-and-notarization). The DMG is built with `hdiutil`.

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

| Metric | Budget | Minimal GPUI app | Minimal Electron app |
| --- | --- | --- | --- |
| Launch to first painted agents board | ≤ 450 ms | 350 ms | 580 ms |
| Memory, all app processes, window open, 5 s after paint | ≤ 100 MB | 72 MB | 140 MB |
| Memory, window closed, 5 s after close | ≤ 70 MB | 54 MB | 89 MB |
| Refresh of the whole board, p95 | ≤ 50 ms | 40 ms | 37 ms |
| Idle CPU, window open, 20 s, no kernel traffic | ≤ 0.6 % of one core | 0.5 % | 0.2 % |
| Idle CPU, window closed | ≤ 0.1 % of one core | 0.0 % | 0.0 % |
| Process count | 1, plus the sidecar when spawned | 1 | 4 |

## Out of Scope

- The inbox view ([gctrl-inbox.md](../../architecture/apps/gctrl-inbox.md) is deprecated).
- Windows and Linux builds. GPUI supports both, but the platform adapters are macOS-only.
- An embedded web view. No desktop view loads HTML.
