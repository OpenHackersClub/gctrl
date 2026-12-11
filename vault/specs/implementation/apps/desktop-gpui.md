# gctrl Desktop — GPUI Implementation

> [!info] Status: Current desktop app
> The GPUI app is the gctrl desktop app ([#258](https://github.com/OpenHackersClub/gctrl/issues/258)). Architecture: [gctrl-desktop-gpui.md](../../architecture/apps/gctrl-desktop-gpui.md). Decision: [adr-desktop-gpui.md](../../architecture/apps/adr-desktop-gpui.md). Slices: [ROADMAP § Desktop on GPUI](../../gctrl/ROADMAP.md#desktop-on-gpui--shipped).

## Project Layout

The app is one Rust crate, `gctrl-desktop`, at `apps/gctrl-desktop/native/`. It is its own Cargo workspace: the kernel workspace and its CI do not build it, because GPUI needs full Xcode and Metal.

The rest of `apps/gctrl-desktop/` supports the crate:

| Path | Holds |
| --- | --- |
| `package.json` | `build.appId` and `build.productName`, which `bundle.sh` reads; pnpm scripts `bundle` (`bundle.sh`; named so the workspace `build` target does not compile the release app), `test` (`cargo test`) and `lint` (`cargo clippy`, warnings denied) |
| `build/icon.png`, `build/icon.icns` | The app icon; `bundle.sh` copies the `.icns` into the bundle |
| `scripts/build-icon.sh` | Regenerates `icon.icns` from `icon.png` with `sips` and `iconutil` |
| `bench/ui-runtime/` | The UI-runtime benchmark harness ([§ Performance Budgets](#performance-budgets)) |

```
apps/gctrl-desktop/native/
├── Cargo.toml
├── rust-toolchain.toml       # Rust 1.100.1; builds gpui 0.3.0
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
| `gpui` | `=0.3.0` | The GPUI framework from crates.io (zed-industries/gpui). The app and `gpui-kit` resolve to this one copy, so their types are shared. The `test-support` feature is a dev-dependency. |
| `gpui-kit` | `=0.13.0`, git rev `770b57d` | `gpui-component` 0.13, `gpui-base` and the Lucide icon assets, built on `gpui` 0.3.0. Pinned to a commit of the `longbridge/gpui-kit` main branch, because the 0.13.0 release on crates.io bundles `gpui-pre` 0.3.16 and no release builds on `gpui`. `deny.toml` allows that one git source and requires a `rev`. The pin moves to a crates.io release once one builds on `gpui`. Components: input, textarea, table, virtual list, select, dialog, sheet, popover, tabs, scroll, Markdown text view, chart, theme, notifications. |
| `tray-icon` | `0.27` | NSStatusItem; GPUI has no status-item API |
| `muda` | `0.22` | The status item's NSMenu and its click events |
| `ureq` | `3` | Blocking HTTP and SSE reads on the GPUI background executor; no Tokio runtime. The `rustls` feature with the bundled Mozilla roots serves the HTTPS update feed |
| `serde`, `serde_json` | `1` | Wire types |
| `objc2-service-management` | `0.3` | `SMAppService` Login Item |
| `objc2-io-kit`, `objc2-core-foundation` | `0.3` | `IOPMAssertionCreateWithName` power fallback |
| `png` | `0.18` | Decodes the status-item icon |
| `sha2` | `0.10` | Checks update downloads |
| `hmac`, `getrandom` | `0.12`, `0.3` | Kernel token proof: HMAC-SHA256 check and the random nonce |
| `regex`, `chrono`, `futures`, `libc`, `log` | — | Route and URL patterns, timestamps, channels, signals, logging |

`gpui` 0.3.0 provides `set_activation_policy`, `show_system_notification`, `set_menus`, `set_dock_menu`, `on_open_urls`, `on_reopen`, `prompt_for_paths`, `QuitMode::Explicit` and AccessKit integration. `gpui-kit` moves `gpui-base`, `gpui-component` and the assets together; its `gpui` requirement and the app's `gpui` pin stay equal, so an upgrade is one version bump of both in one PR.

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
  P->>K: GET /api/auth/proof?nonce=<hex>, no token (1 s timeout)
  alt answers with a valid proof
    P-->>S: external kernel, do not spawn
  else answers without a valid proof
    rect rgba(220,38,38,0.15)
      P-->>S: port held by another process, do not spawn, probe again on the backoff schedule
    end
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

## Kernel Sidecar

`kernel/sidecar.rs` is the only code that spawns, watches and stops the bundled kernel.

1. The supervisor starts `gctrl-kernel serve --port 4318 --host 127.0.0.1 --db ~/Library/Application Support/gctrl/gctrl.duckdb --board-dir <vault>`, with the vault from [§ Login Item and vault](#login-item-and-vault).
2. The kernel binds `127.0.0.1` only, never `0.0.0.0`, so the bundled kernel is not reachable from the network.
3. The sidecar's `PATH` gains the Homebrew and user bin directories, because a LaunchServices launch omits them and the kernel's drivers run `gh`, `git` and `wrangler`.
4. Kernel output goes to `~/Library/Logs/gctrl/desktop-kernel.log`.
5. The probe sends `GET /health`, then `GET /api/auth/proof` without the token ([§ Kernel Client](#kernel-client) rule 8), each with a 1 s timeout. If nothing answers, the supervisor spawns the bundled kernel. If the process on the port proves it holds the token, the supervisor uses it and spawns nothing. If any other process answers, including a kernel without the proof route, the supervisor must not spawn a second kernel on the port: it logs the error, stays in the `Foreign` state and probes again on the backoff schedule.
6. Before every respawn the supervisor probes again, so a kernel started in the meantime (for example `gctrld serve` from a terminal) wins and the bundled one stays down. A run that lasts 60 s resets the backoff schedule.
7. Views never spawn the kernel and never know where its binary is; all kernel access is HTTP.

## Kernel Client

1. `KernelClient` is a trait with one transport method, `send(Request)`, and `stream` for SSE. `kernel/api/<area>.rs` holds one typed function per kernel route the views call, with that route's wire types. Views call those functions through the `Kernel` global; tests install `FakeKernel` in its place.
2. The base URL is `http://127.0.0.1:4318`. `GCTRL_KERNEL_URL` overrides it in dev builds only.
3. Each request runs on the background executor and delivers its result to the owning entity on the foreground executor.
4. The connect timeout is 2 s. The read timeout is 10 s, except `GET /api/agents`, which is 30 s, because the kernel scans transcripts on a cold index.
5. If a request fails, the view keeps its last good data and shows a toast for 4 s with the kernel's error text, with any `NNN: ` status prefix removed.
6. `GET /api/sessions/stream` and `GET /api/sessions/{id}/stream` are read as SSE. On disconnect the reader reconnects after 1 s with `Last-Event-ID`. On a `replay_gap` event the view refetches its list.
7. Polling stops while no window shows the view, and restarts on the next show.
8. Every request carries `Authorization: Bearer <token>`, SSE streams included, except `GET /health` and `GET /api/auth/proof`. The token is `GCTRL_API_TOKEN` when set and not blank, otherwise the trimmed contents of `api-token` in the kernel's data directory (`~/Library/Application Support/gctrl/`). The app reads the token and never writes it; a kernel the app spawns creates the file and inherits `GCTRL_API_TOKEN` from the app's environment.
9. The client must not send the token until the process on the port proves it holds the same token. It sends `GET /api/auth/proof?nonce=<32 hex characters from the OS random source>` without the token and compares the answer's `proof` with HMAC-SHA256 (key: the token's ASCII text, message: the nonce) in constant time. If the proof route answers anything but a matching proof, or no token is available, every request fails with the error "not the gctrl kernel: <reason>" and the token is not sent.
10. A verified proof holds until a request fails without an answer or answers `401`; the next request proves the kernel again. Every SSE stream open proves the kernel again, because a reconnect may reach a different process.
11. The client follows no redirects, so the token never leaves the kernel's origin.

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

Each view must keep parity with the SPA component named in the reference column. Parity means the same kernel calls, the same columns, filters and actions, and the same empty and error states; it does not require pixel identity.

| View | Reference | Requirements |
| --- | --- | --- |
| Issue board | `KanbanBoard`, `IssueCard`, `ProjectSelector`, `IssueDetailPanel`, `CreateIssueDialog`, auto-dispatch in `App.tsx` | Dragging a card to another column calls `issues.move`; on error the card returns to its column. A move runs the auto-dispatch sequence in `App.tsx` (`team.recommend`, `team.render`, `issues.assign`, prompt comment) under the same conditions. |
| Gantt | `GanttBoard` | Dragging a bar calls `issues.schedule` with whole-day dates. Unscheduled issues list in a tray; dropping one on the axis calls `issues.schedule`. |
| Agents board | `AgentsPage`, `AgentRunCard`, `AgentDetailPane`, `GatherDialog`, `ProjectFilter`, `LaneLinks` | Column rules match `lib/agent-lanes.ts`, including Needs you from pending inbox requests and `blocked`/`handoff` session maps. Clicking a card calls `agents.open`. Approve buttons call `agents.approve`. Multi-select feeds `agents.gather`. Cards render with `uniform_list` when a lane holds more than 200 runs. Session search ([agent-panel.md § Board page](../../architecture/apps/agent-panel.md#board-page) item 9) has no SPA counterpart; the board's page element holds focus so ⌘K, ⌘F and typed keys reach it. |
| Analytics | `AnalyticsPage` | Five tabs: Overview (KPIs, cost table), Sessions (list, detail with prompts and span tree, live stream), Usage (network panel), Evals (rules, score lookup), Contributions (sync status). Session and prompt lists are virtualized. |
| New agent | `NewAgentPage` | Filterable project list (arrow keys move the selection, Enter moves to the prompt), harness choice, prompt textarea; `⌘↩` or Start calls `POST /api/agents`. The last project and harness persist in `new-agent.json` in the app's data directory. |
| Schedule | `SchedulePage` | KPI strip, status grid, routine cards with a sparkline of the last 30 runs within 30 days, detail drawer, run rows; run now, enable and disable call `schedules.*`. |
| Settings | `MacosSpacesPage` | Accessibility state with a prompt button, capability rows, Space list with rename and switch. |

Text entry (issue title and body, comments, filters, Space names) uses the `gpui-component` input. Issue bodies and comments render with its Markdown view.

## Platform Adapters

### Status item

1. The menu has, in order: an "Awake for <label>" header when a timed window is active, "Keep Mac awake" (checkbox), "Awake for 1 hour", "Awake for 4 hours", a separator, "Open gctrl", "Quit gctrl". `platform/status_item.rs` builds the menu, and its tests pin the order and labels.
2. The tooltip is "gctrl — keeping your Mac awake" when awake and "gctrl — Mac can sleep" otherwise.
3. The adapter reads `GET /api/macos/power` at launch, after every menu action, and every 30 s.
4. If the kernel reports `supported: false`, the adapter holds a `kIOPMAssertionTypeNoDisplaySleep` assertion itself, and the menu starts with a disabled item "Kernel power unavailable — using app fallback".

### Windows and activation

1. Closing the last window must not quit the app. The app switches to the `Accessory` activation policy, so it leaves the Dock and keeps the status item.
2. Opening a window switches the policy to `Regular` and activates the app.
3. "Quit gctrl" in the status item or `⌘Q` stops the sidecar it spawned (SIGTERM, then SIGKILL after 5 s) and exits.

### `gctrl://` scheme

`platform/url_scheme.rs` holds the allowlist as regular expressions, and its tests cover each accepted and rejected shape. Rejected shapes: a query string, a fragment, NUL, CR or LF, more than 512 bytes, or any path not in the allowlist. Focus URLs `POST /api/comm/focus`; inbox URLs open `/agents`.

### External links

`platform/external_url.rs` opens every link a view shows from kernel data: PR, issue and report links, GitHub issue links and contribution references. A view must not call `open_url` directly.

1. A `https://` URL with a host opens in the default browser.
2. A `http://` URL opens only if its host is `localhost`, `127.0.0.1` or `[::1]`, with an optional port and no user info.
3. The helper refuses every other URL, including `file:`, `smb:`, `afp:`, `javascript:`, `data:` and app schemes, and any URL with whitespace, a control character or a backslash. A refused link opens nothing, and the app logs a warning. A report link that the helper refuses renders as plain text.

### Login Item and vault

The app keeps its own state in `~/Library/Application Support/gctrl-desktop/`, the directory every gctrl desktop build has used, so an upgrade finds the operator's choices. The kernel's data stays in `~/Library/Application Support/gctrl/`.

1. On first launch from `/Applications` or `~/Applications`, the app registers itself with `SMAppService.mainApp` and writes the marker file `login-item-registered` to its state directory. If the marker exists, the app must not register again. A bundle anywhere else, such as a build in `dist/`, never registers.
2. The vault matters only when the app spawns the bundled kernel. It is `GCTRL_BOARD_DIR` when set; otherwise the stored path in `vault-config.json` in the state directory; otherwise the result of a folder picker, stored for the next launch. The file holds `{"vaultPath": "<dir>", "configuredAt": "<RFC 3339 time>"}`; the shape stays fixed, so an upgrade keeps the stored choice. When a kernel on the port proves it holds the token, no picker appears.

### Updates

Updates come from a feed of signed `.zip` releases. Sparkle 2 is not used: it adds an Objective-C framework and its own update UI, and the feed needs only `codesign` checks.

1. A packaged build reads `https://updates.gctrl.dev/mac/latest.json` (`{version, url, sha256}`) at launch and every 4 h, over HTTPS only. A packaged build runs from a `.app` bundle whose signature has a designated requirement other than its own cdhash, that is, a Developer ID signature. A bare binary, an unsigned or ad-hoc signed bundle, and `GCTRL_UPDATES=0` never check.
2. The feed's `version` must match `^[0-9]+\.[0-9]+\.[0-9]+$`. Any other value fails the check before any download. A version not higher than the running `major.minor.patch` is ignored.
3. The release `url` must be HTTPS. The download's SHA-256 must equal the feed's `sha256`.
4. The zip is written to and extracted with `ditto` in `~/Library/Caches/gctrl/update/`. The app deletes that directory, or a symlink or file in its place without following it, and creates it again with mode 0700 before each download. No path the updater creates or deletes contains feed data. The staged bundle is `update/gctrl.app`.
5. The staged bundle's `CFBundleShortVersionString` must equal the feed's `version` and be higher than the running version, so a downgrade or a reinstall of the running version never stages. The bundle must then pass `codesign --verify --deep --strict` and satisfy the running app's designated requirement, so only a bundle from the same Developer ID stages.
6. At quit, the app runs the checks of rule 5 again, immediately before it hands the move to a shell that waits for the app to exit. If a check fails, the installed bundle stays and the app logs the reason.

The feed is a Cloudflare R2 bucket served at `https://updates.gctrl.dev/mac/`:

```
https://updates.gctrl.dev/mac/
├── latest.json                 # {version, url, sha256} of the newest release
└── gctrl-<version>-mac.zip     # ditto zip of the Developer ID signed gctrl.app
```

`release-mac.yml` publishes only from a `v*` tag. It uploads the zip before `latest.json`, so the manifest never names a missing file, and skips the upload when the R2 secrets are absent or the build is ad hoc signed. The GitHub Release for the tag carries the same zip and `latest.json` next to the DMG.

## Packaging

1. `bundle.sh` reads the bundle identifier from `build.appId` in `apps/gctrl-desktop/package.json`, which also records `build.productName`. `Info.plist` sets the product name `gctrl` and the `gctrl` URL scheme. The identifier never changes: the operator's Login Item, URL-handler registration and privacy grants are keyed to it.
2. The app binary and the kernel are universal2 (arm64 and x86_64). Each architecture builds with Apple's toolchain (`cargo build --target`), and `lipo` fuses the two; `cargo-zigbuild` is not used, because zig's archiver fails to link the `ring` crate's assembly. The kernel stays at `Contents/Resources/kernel/gctrl-kernel` and is signed separately, with the identifier `<bundle id>.kernel`, before the bundle that seals it.
3. The hardened runtime is on. The app requests no `allow-jit` or `allow-unsigned-executable-memory` entitlement; `entitlements.plist` grants only `com.apple.security.automation.apple-events`. The app is not sandboxed, so it needs no network entitlement.
4. Release builds compile Metal shaders at build time; the `runtime_shaders` feature is for dev builds only, because it compiles shaders on every launch. Build machines need the Metal Toolchain (`xcodebuild -downloadComponent MetalToolchain`).
5. Signing and notarization use `codesign` and `xcrun notarytool` with the credentials in [§ Code Signing and Notarization](#code-signing-and-notarization). Without `GCTRL_SIGN_IDENTITY` the bundle is signed ad hoc and not notarized. The DMG is built with `hdiutil`.
6. `scripts/bundle.sh` runs the whole sequence and writes `dist/gctrl.app`, the DMG, and the feed's zip and `latest.json`. `--arch native` builds for the host architecture only; `--skip-kernel` and `GCTRL_KERNEL_BIN` skip the kernel build. `--stage` splits the sequence: `build` compiles and assembles `dist/gctrl.app`, signed ad hoc; `package` signs an existing `dist/gctrl.app` with `GCTRL_SIGN_IDENTITY`, notarizes it and writes the DMG, zip and `latest.json`; `all` (the default) runs both. `package` takes the bundle identifier and version from the checkout and refuses a bundle whose `Info.plist` differs.

## Code Signing and Notarization

### One-time Apple setup

1. An active Apple Developer Program membership.
2. A `Developer ID Application` certificate, exported from Keychain Access as a `.p12` with a password.
3. An App Store Connect API key with the App Manager role: the `.p8` file, its Key ID and the Issuer ID.
4. The bundle identifier from `build.appId`, registered in the developer account.

### Local builds

| Variable | Purpose |
| --- | --- |
| `GCTRL_SIGN_IDENTITY` | `codesign` identity: the `Developer ID Application: …` name or its SHA-1. Unset means an ad-hoc signature. |
| `APPLE_API_KEY` | Path to the App Store Connect key (`.p8`) |
| `APPLE_API_KEY_ID` | Key ID of that key |
| `APPLE_API_ISSUER` | Issuer ID (UUID) |

`bundle.sh` notarizes and staples only when the identity and all three `APPLE_API_*` variables are set.

### CI secrets

`.github/workflows/release-mac.yml` runs on `v*` tags and on manual dispatch, on macOS runners with full Xcode, in two jobs:

1. **`build`** compiles the app and the kernel (`bundle.sh --stage build`), runs the ad-hoc `package` stage as a smoke test, and uploads `gctrl.app` as a tar artifact. It has a read-only token and no secrets, so no build script or proc macro sees signing material.
2. **`publish`** runs only for `refs/tags/v*`, in the `release` GitHub environment. It checks out the tagged source, unpacks the artifact, imports the certificate into a temporary keychain that locks after 15 minutes idle, runs `bundle.sh --stage package`, attaches the DMG, zip and `latest.json` to the GitHub Release with `gh`, and publishes the update feed. A final step that always runs deletes the keychain and the `.p8` key.

A manual dispatch from a branch runs `build` only. The secrets below are environment secrets of `release`, whose deployment rule admits only `v*` tags.

| Secret | Use |
| --- | --- |
| `MAC_CSC_LINK` | Base64 of the Developer ID `.p12`. The workflow imports it into a temporary keychain and exports the identity's SHA-1 as `GCTRL_SIGN_IDENTITY`. |
| `MAC_CSC_KEY_PASSWORD` | Password of the `.p12` |
| `APPLE_API_KEY_BASE64` | Base64 of the `.p8`; the workflow writes it to a file and exports `APPLE_API_KEY` |
| `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` | Passed through to `bundle.sh` |
| `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`, `R2_ENDPOINT`, `R2_BUCKET` | Update-feed upload ([§ Updates](#updates)); optional |

Without `MAC_CSC_LINK` the `publish` job attaches the ad-hoc-signed build to the release and skips the feed upload.

### Verification

```sh
codesign --verify --deep --strict --verbose=2 dist/gctrl.app
xcrun stapler validate dist/gctrl.app
spctl -a -t exec -vv dist/gctrl.app
```

A kernel signed with a different identity than the bundle, or not signed at all, makes Gatekeeper report the app as damaged on a Mac that has never held the signing certificate, while the build machine accepts it. Test each signing change by opening the downloaded DMG on such a Mac.

## Testing

| Layer | Tool | Covers |
| --- | --- | --- |
| Pure logic | `cargo test` | Route parser (the cases of the SPA's `useRoute.test.ts`), URL allowlist, external-link rule, status-item menu builder, sidecar backoff schedule and probe outcomes, token proof (valid, wrong, missing route), updater version, staging and downgrade rules, lane and column rules (the cases of the SPA's `agent-lanes` tests) |
| Transport | `cargo test` with a loopback stub server | The bearer token reaches requests and SSE streams only after a valid proof; a wrong or missing proof sends no token |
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
- A Mac App Store build ([gctrl-desktop-gpui.md § Distribution](../../architecture/apps/gctrl-desktop-gpui.md#distribution)).
- An embedded web view. No desktop view loads HTML.
