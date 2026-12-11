# ADR: Desktop App on GPUI

- **Status:** Accepted
- **Date:** 2026-12-01
- **Specs:** [gctrl-desktop-gpui.md](gctrl-desktop-gpui.md), [desktop-gpui.md](../../implementation/apps/desktop-gpui.md)
- **Supersedes:** [gctrl-desktop.md § Tech Stack Decision: Electron](https://github.com/OpenHackersClub/gctrl/blob/ce989638bde6feaa48e50a069a7f0261388f2ba7/vault/specs/architecture/apps/gctrl-desktop.md#tech-stack-decision-electron), removed with the Electron sources ([#258](https://github.com/OpenHackersClub/gctrl/issues/258))

## Context

- gctrl Desktop is an Electron 34 app. Its renderer loads the board SPA from `apps/gctrl-board/web/`; its main process owns the kernel sidecar, the menu-bar status item, the `gctrl://` scheme, the Login Item, the vault picker and auto-update (`apps/gctrl-desktop/src/main/`, about 1,900 lines).
- The Electron decision accepted 150–300 MB of RAM because desktop was "a tool the user opens deliberately, not a background daemon" ([gctrl-desktop.md § Why Electron wins](https://github.com/OpenHackersClub/gctrl/blob/ce989638bde6feaa48e50a069a7f0261388f2ba7/vault/specs/architecture/apps/gctrl-desktop.md#why-electron-wins-for-gctrl), point 5). The app registers as a Login Item (`login-item.ts`) and keeps the prevent-sleep status item for as long as the user is logged in, so it is resident from login to logout.
- The kernel is a separate Rust binary reached over HTTP; the desktop app gains nothing from sharing a process with it, and the invariants in [gctrl-desktop-gpui.md § Architectural Position](gctrl-desktop-gpui.md#architectural-position) keep it that way.
- The board SPA also serves the local-dev web and Cloudflare Worker modes, and keeps doing so under every option below.
- The inbox view is deprecated ([gctrl-inbox.md](gctrl-inbox.md)), so it is outside the parity target.

## Decision

Build the desktop app as a native GPUI app (`gpui =0.3.0` from crates.io, with `gpui-component` 0.13 through `gpui-kit`, pinned to a commit that builds on it) with a native view for every desktop route except the inbox. The board SPA stays the UI of the web and cloud modes. Electron sources are removed at the cutover slice ([#258](https://github.com/OpenHackersClub/gctrl/issues/258)), after the GPUI build meets the parity and performance budgets in [desktop-gpui.md](../../implementation/apps/desktop-gpui.md).

GPUI is chosen over Dioxus Desktop on framework longevity ([§ Criteria](#criteria), criterion 3). With the window closed the two use 54 MB and 57 MB, so resident cost does not separate them. GPUI is the UI framework of the Zed editor, maintained by the company that ships that editor on it. Dioxus's future is the less certain of the two: its next renderer, Blitz, is pre-alpha, and 0.8 is in alpha. GPUI's lead with a window open (72 MB in 1 process against 97 MB in 4) and on launch (350 ms against 641 ms) supports the choice.

### GPUI source

The app depends on the `gpui` crate (0.3.0, zed-industries/gpui). Two GPUI copies cannot share types, so the component library must build on the same copy. `gpui-kit` 0.13.0 on crates.io bundles `gpui-pre` 0.3.16 and does not. The `main` branch of `longbridge/gpui-kit` depends on `gpui =0.3.0` from the migration commit onward, so the app pins `gpui-kit` to a commit of that branch. Replacing the components with app-owned ones or vendoring them would duplicate about forty `gpui_kit::` imports of input, tabs, table, virtual list, tooltip and test helpers; a git pin costs one `deny.toml` exception and ends when a release builds on `gpui`.

## Options Considered

| Option | Buys | Costs |
| --- | --- | --- |
| Keep Electron | One UI codebase for desktop, web and cloud; no migration | The most memory with no window (89 MB, 3 processes); V8 JIT entitlements; a 414 MB Electron framework in the bundle |
| GPUI native (chosen) | One process; least memory with no window (54 MB); one Metal renderer with no GPU-memory spikes in any run; maintained by the company whose editor is built on it | A UI codebase separate from the web SPA; pre-1.0 framework whose APIs follow Zed's needs, with breaking changes between snapshots; no status-item API and no built-in text input, filled by `tray-icon` and `gpui-component`; builds need full Xcode and Metal; 0.3–0.5 % idle CPU with a window open |
| Dioxus Desktop 0.7 (Rust components, WKWebView via wry 0.53) | Views are HTML and CSS, so the SPA's markup and Tailwind classes port with little change; the same components can target Dioxus's web renderer, so desktop and web could share one Rust codebase; status item (`tray-icon` re-export), menus (`muda`), multiple windows, global shortcuts and `dx bundle` with `codesign` and `notarytool` are built in; WebKit supplies text input and IME | Four processes with a window open (app, WebContent, GPU, Networking) and three with it closed; the slowest launch at 500 cards (641 ms); DOM edits cross a localhost WebSocket; open-URL events arrive only through tao's `Event::Opened` in a custom event handler, and cold-launch delivery is unverified; sharing a codebase with web means rewriting the SPA too |
| Dioxus Native 0.7 (Blitz 0.2, Vello on wgpu) | One process with no web view; HTML and CSS views | Blitz 0.2 describes itself as pre-alpha; no drag, wheel or focus events; no status item, menu or multi-window API; the most memory measured (240 MB at 500 cards, 176 MB of it GPU memory) and the slowest at 5,000 cards (1,152 ms) |
| egui (eframe 0.37, wgpu) | Least memory and fastest launch with a window open (64 MB, 325 ms); 0.0 % idle CPU; built-in text input, in-app drag and drop, tables, virtualized lists and AccessKit | winit 0.30 has no open-URL event and panics if its app delegate is replaced, so receiving `gctrl://` links and the link router's URLs ([#228](https://github.com/OpenHackersClub/gctrl/issues/228)) needs an unverified Apple Event handler; eframe exits when its window closes, so a menu-bar app hides the window instead; no CSS, and a native look is a non-goal; no status item, Login Item or notifications; occasional GPU-memory spikes (3 of 15 launch runs) |
| Tauri 2 (WKWebView + SPA) | Keeps one UI codebase; smaller framework than Electron | Same WKWebView process model as Dioxus Desktop, so the app stays multi-process; WebKit is a second engine the SPA's drag-and-drop and SSE code must be tested on; not measured, with Dioxus Desktop as the closest measured proxy |
| GPUI shell + embedded web view (`gpui-webview` over Wry) | Native status item and windows with the SPA reused inside | `gpui-webview` 0.11 calls itself experimental, and without `gpui-fast` the web view covers GPUI popovers and menus; the WebKit processes return, giving up GPUI's process and memory result |

## Criteria

1. **Resident cost**: memory summed over all app processes, process count and idle CPU, because the app runs from login to logout, mostly with no window open.
2. **Launch to content**: exec to the first frame that shows data.
3. **Longevity** (deciding between GPUI and Dioxus Desktop): confidence that the framework is maintained for the app's lifetime, and how often it breaks.
4. **macOS coverage**: status item, open-URL events, Login Item, activation policy, menus, notifications, accessibility.

Migration effort is not a criterion. The lines to port, the number of UI codebases and how closely a framework reuses the SPA's markup are recorded under [§ Options Considered](#options-considered) and do not weigh in the decision.

Measured in [§ Benchmark](#benchmark) at 500 cards:

| Criterion | Electron | GPUI | egui | Dioxus Desktop | Dioxus Native |
| --- | --- | --- | --- | --- | --- |
| 1. Window closed | 89 MB, 3 processes | 54 MB, 1 | 65 MB, 1 (hidden) | 57 MB, 3 | not supported |
| 1. Window open | 140 MB, 4, 0.2 % CPU | 72 MB, 1, 0.5 % | 64 MB, 1, 0.0 % | 97 MB, 4, 0.2 % | 240 MB, 1, 0.0 % |
| 2. Launch to first frame | 580 ms | 350 ms | 325 ms | 641 ms | 512 ms (commit) |
| 3. Framework status | Stable | Pre-1.0 snapshot; Zed ships on it | 0.x, breaking releases | 0.7 stable, 0.8 alpha; next renderer pre-alpha | Pre-alpha |
| 4. Gaps for gctrl | None | Status item, Login Item | Open-URL events, status item, Login Item, notifications, windowless mode | Login Item, notifications; cold-launch URL delivery unverified | Drag, wheel and focus events; status item, menus, windows |

- Dioxus Native fails criterion 4: without drag events and a multi-window API it cannot host the boards.
- egui fails criterion 4 on open-URL events. The link router ([#228](https://github.com/OpenHackersClub/gctrl/issues/228)) makes gctrl-desktop the default browser, so the app must receive every URL macOS opens.
- Electron loses criterion 1 to every Rust option except Dioxus Native.
- GPUI and Dioxus Desktop tie on criterion 1 with the window closed (54 MB and 57 MB). GPUI leads with a window open (72 MB in 1 process against 97 MB in 4), on criterion 2 (350 ms against 641 ms) and on criterion 3. Dioxus Desktop leads on criterion 4 through its built-in status item and bundler; GPUI fills those gaps with `tray-icon`, `muda` and `objc2-service-management`.

Criterion 3 decides between GPUI and Dioxus Desktop; the window-open and launch margins support it.

## Benchmark

The harness is [`apps/gctrl-desktop/bench/ui-runtime/`](../../../../apps/gctrl-desktop/bench/ui-runtime/README.md); raw runs are in its `results/`. Every app renders the same synthetic agents board (8 project lanes × 5 state columns of cards) with no kernel traffic. Memory is `phys_footprint` summed over every process of the app, including the WKWebView processes that launchd starts for Dioxus Desktop. Machine: Apple M3 Ultra, 96 GiB, macOS 26.2. Versions: Electron 34.5.8; `gpui` 0.2.2 with `runtime_shaders`; eframe 0.37.0 on wgpu; Dioxus 0.7.10 with the `desktop` (wry 0.53, WKWebView) and `native` (Blitz 0.2, Vello) renderers.

**500 cards** (median of 5 cold starts; window closed and refresh: median of 3):

| | Electron | GPUI | egui | Dioxus Desktop | Dioxus Native |
| --- | --- | --- | --- | --- | --- |
| Launch to first painted frame | 580 ms | 350 ms | 325 ms | 641 ms | 512 ms ¹ |
| Memory, window open | 140 MB | 72 MB | 64 MB | 97 MB | 240 MB ² |
| Processes, window open | 4 | 1 | 1 | 4 | 1 |
| Idle CPU, window open | 0.2 % | 0.5 % | 0.0 % | 0.2 % | 0.0 % |
| Memory, window closed | 89 MB, 3 processes | 54 MB | 65 MB ³ | 57 MB, 3 processes | — |
| Full refresh, p95 | 37 ms | 40 ms | 8 ms ⁴ | 54 ms | — ¹ |
| Binary or framework size | 414 MB framework | 5.6 MB | 14.4 MB | 5.5 MB | 26.7 MB |

1. Dioxus Native has no paint hook, so its launch is measured to the first commit, before layout and paint, and its refresh is not measurable.
2. 176 MB of it is GPU memory ("Owned physical footprint (unmapped) (graphics)" in `footprint`) allocated by the Vello renderer.
3. eframe exits when its root window closes; this is the window hidden, the windowless state an eframe menu-bar app uses.
4. eframe starts the next frame as soon as a repaint is requested rather than on the display's refresh, so its refresh time excludes the wait for the next display frame (up to 8–17 ms) that the other apps include.

**Launch and memory by board size** (launch ms / memory MB, window open, median of 5):

| Cards | Electron | GPUI | egui | Dioxus Desktop | Dioxus Native |
| --- | --- | --- | --- | --- | --- |
| 50 | 580 / 187 | 314 / 48 | 304 / 51 | 585 / 79 | 467 / 226 |
| 500 | 580 / 140 | 350 / 72 | 325 / 64 | 641 / 97 | 512 / 240 |
| 5,000 | 726 / 284 | 779 / 261 | 472 / 154 | 773 / 185 | 1,152 / 325 |
| 5,000, virtualized list (median of 3) | — | 243 / 59 | 281 / 62 | — | — |

**Refresh at 5,000 cards** (the whole board replaced 20 times, 250 ms apart, as the agents-board poll does; median and p95, median of 3 runs): Electron 336 ms (p95 375), GPUI 289 ms (295), Dioxus Desktop 150 ms (153), egui 69 ms (72) ⁴. With virtualized lists: GPUI 18 ms (20), egui 3.6 ms (3.9) ⁴. Memory after the 20 refreshes: Electron 694 MB, GPUI 283 MB, Dioxus Desktop 186 MB, egui 146 MB.

**Reference, the installed `gctrl.app`** (Electron with the React SPA on its default route; median of 3): first window 592 ms, 147 MB in 4 processes, 0.65 % idle CPU. The bundle is 564 MB, of which the Electron framework is 414 MB and the kernel 145 MB.

Reading the numbers:

- GPUI and egui both rebuild their UI every frame. Unvirtualized, egui lays out 5,000 cards in 472 ms and 154 MB against GPUI's 779 ms and 261 MB. With virtualized lists the two are within 40 ms and 3 MB. [desktop-gpui.md § Views](../../implementation/apps/desktop-gpui.md#views) requires virtualized lists for long lanes and session lists.
- Five of the 45 launch runs on wgpu or WebKit renderers jumped to 520–994 MB: egui 3 of 15, Dioxus Native 1 of 15 and Dioxus Desktop 1 of 15. In the egui and Dioxus Native spikes the extra memory is GPU memory (724 MB in one egui run); the Dioxus Desktop spike was not broken down. The medians above include those runs; the ranges are in `results/`. GPUI, which draws with Metal directly, had none in 27 runs.
- With the window closed, WebKit's WebContent process exits, and Dioxus Desktop keeps its GPU and Networking processes, as Electron keeps its GPU and network helpers.
- With a window open, GPUI idles at 0.3–0.5 % of a core because its display link runs a frame callback every vsync. egui repaints only on input and idles at 0.0 %. A hidden eframe window wakes every 10 ms according to its source, which stays below the sampler's 0.05 % resolution over 20 s.
- Electron uses more memory at 50 cards (187 MB) than at 500 (140 MB), with tight ranges in both series (185.6–187.4 MB and 139.3–141.8 MB); the cause is unmeasured. Its 694 MB after 20 refreshes at 5,000 cards includes garbage V8 has not yet collected.

Limits of the measurement:

- One machine. Memory pressure, display refresh rate and GPU differ on smaller Macs, and none of that is measured here.
- The minimal Electron app renders plain DOM without React and replaces the DOM on refresh. Dioxus diffs its virtual DOM, so its refresh changes only the titles. GPUI and egui rebuild every element by design.
- The GPUI app compiles its Metal shaders at launch (`runtime_shaders`); release builds precompile them. The benchmark uses `gpui` 0.2.2, while the app is built on `gpui` 0.3.0; [desktop-gpui.md § Performance Budgets](../../implementation/apps/desktop-gpui.md#performance-budgets) holds its measurements.
- Dioxus Native's launch stops at the first commit (footnote 1), and egui's refresh excludes the display wait (footnote 4); neither is directly comparable on those rows.
- `window_ms` (first on-screen window) is in the raw results but omitted above, because the window server reports some windows after their first present, later than the app's own paint signal.

## Consequences

- **Easier:** one app process; no JIT entitlements; kernel and desktop share one language and toolchain; the status item and menus are native AppKit objects.
- **Harder:** GPUI's APIs follow what Zed needs, so features Zed does not use (status item, Login Item) come from other crates or from gctrl, and a Zed refactor can break them. Desktop and web views diverge; each SPA change that affects a desktop route needs a matching GPUI change until the web mode drops that route. Desktop view tests move from Vitest and Playwright to `#[gpui::test]`. Build machines need full Xcode and the Metal Toolchain. Each `gpui` or `gpui-kit` upgrade can break APIs, so upgrades are deliberate, one per PR. `gpui-kit` is pinned to a git commit until a release builds on `gpui`.
- **Expensive to reverse:** the Electron sources (`apps/gctrl-desktop/src`, the electron-builder configuration, the notarize hook) and the board SPA's preload shim are removed ([#258](https://github.com/OpenHackersClub/gctrl/issues/258)). Returning to Electron means restoring its main process (status item, sidecar, URL scheme, Login Item, vault, updater) and the shim from the history before that issue. The SPA's views are unaffected, so the renderer side costs little to restore.
