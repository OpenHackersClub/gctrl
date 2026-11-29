# ADR: Desktop App on GPUI

- **Status:** Proposed
- **Date:** 2026-11-29
- **Specs:** [gctrl-desktop-gpui.md](gctrl-desktop-gpui.md), [desktop-gpui.md](../../implementation/apps/desktop-gpui.md)
- **Supersedes on acceptance:** [gctrl-desktop.md § Tech Stack Decision: Electron](gctrl-desktop.md#tech-stack-decision-electron)

## Context

- gctrl Desktop is an Electron 34 app. Its renderer loads the board SPA from `apps/gctrl-board/web/`; its main process owns the kernel sidecar, the menu-bar status item, the `gctrl://` scheme, the Login Item, the vault picker and auto-update (`apps/gctrl-desktop/src/main/`, about 1,900 lines).
- The Electron decision accepted 150–300 MB of RAM because desktop was "a tool the user opens deliberately, not a background daemon" ([gctrl-desktop.md § Why Electron wins](gctrl-desktop.md#why-electron-wins-for-gctrl), point 5). The app registers as a Login Item (`login-item.ts`) and keeps the prevent-sleep status item for as long as the user is logged in, so it is resident from login to logout.
- The kernel is a separate Rust binary reached over HTTP; the desktop app gains nothing from sharing a process with it, and the invariants in [gctrl-desktop-gpui.md § Architectural Position](gctrl-desktop-gpui.md#architectural-position) keep it that way.
- The board SPA also serves the local-dev web and Cloudflare Worker modes, and keeps doing so under every option below.
- The inbox view is deprecated ([gctrl-inbox.md](gctrl-inbox.md)), so it is outside the parity target.

## Decision

Build the desktop app as a native GPUI app (`gpui-component =0.11.0`, which pins `gpui-pre =0.3.14`) with a native view for every desktop route except the inbox. The board SPA stays the UI of the web and cloud modes. Electron sources are removed at the cutover slice ([#258](https://github.com/OpenHackersClub/gctrl/issues/258)), after the GPUI build meets the parity and performance budgets in [desktop-gpui.md](../../implementation/apps/desktop-gpui.md).

## Options Considered

| Option | Buys | Costs |
| --- | --- | --- |
| Keep Electron | One UI codebase for desktop, web and cloud; no migration | Four processes and the memory measured below for a resident app; V8 JIT entitlements; a 414 MB Electron framework in the bundle |
| GPUI native (chosen) | One process; lowest measured memory and launch time; no JavaScript runtime or JIT entitlements; Rust in both kernel and desktop | A second UI codebase: about 7,000 lines of SPA pages and components (excluding the inbox) are reimplemented, and later view changes are made twice; pre-1.0 framework tied to Zed, with breaking changes between snapshots; no status-item API and no built-in text input, filled by `tray-icon` and `gpui-component`; builds need full Xcode and Metal |
| Tauri 2 (WKWebView + SPA) | Keeps one UI codebase; smaller framework than Electron | WKWebView runs its own WebContent, Networking and GPU processes, so the app stays multi-process; WebKit is a second engine the SPA's drag-and-drop and SSE code must be tested on; not measured here, so its memory win over Electron is unquantified |
| GPUI shell + embedded web view (`gpui-webview` over Wry) | Native status item and windows with the SPA reused inside | `gpui-webview` 0.11 calls itself experimental, and without `gpui-fast` the web view covers GPUI popovers and menus; the WebKit processes return, giving up the memory result that motivates the change |

## Criteria

1. **Resident cost** (deciding): memory summed over all app processes, process count and idle CPU, because the app runs from login to logout.
2. **Launch to content**: exec to the first frame that shows data.
3. **Maintenance**: how many UI codebases, and how often the framework breaks.
4. **macOS coverage**: status item, URL scheme, Login Item, activation policy, menus, notifications, accessibility.

Measured in [§ Benchmark](#benchmark):

- **Criterion 1:** GPUI uses 35 MB less with no window (54 MB against 89 MB) and 68 MB less with a 500-card board open (72 MB against 140 MB), in one process instead of three or four. Electron idles lower with a window open (0.2 % against 0.5 % of a core); with no window both idle at 0.0 %.
- **Criterion 2:** GPUI paints a 500-card board 230 ms sooner (350 ms against 580 ms). Refreshing that board takes the same time in both (33 ms and 37 ms).
- **Criterion 3:** Electron wins; GPUI adds a second UI codebase.
- **Criterion 4:** GPUI covers it with two additions: `tray-icon` for the status item and `gpui-component` for text input.

Criterion 1 decides, because its cost recurs for every hour the operator is logged in, while the second codebase costs effort per view change. The margin is tens of megabytes, not hundreds, so the decision depends on the second codebase staying cheap: if each desktop view change routinely needs a matching SPA change, criterion 3 outweighs the memory saving, and this ADR should be revisited.

## Benchmark

The harness is [`apps/gctrl-desktop/bench/ui-runtime/`](../../../../apps/gctrl-desktop/bench/ui-runtime/README.md); raw runs are in its `results/`. Both minimal apps render the same synthetic agents board (8 project lanes × 5 state columns of cards) with no kernel traffic. Memory is `phys_footprint` summed over every process of the app. Machine: Apple M3 Ultra, 96 GiB, macOS 26.2; Electron 34.5.8; GPUI `gpui` 0.2.2 from crates.io with `runtime_shaders`.

**Launch and resident cost, window open** (median of 5 cold starts):

| Cards | Launch to painted board, Electron | GPUI | Memory, Electron | GPUI | Processes, Electron | GPUI | Idle CPU, Electron | GPUI |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 50 | 580 ms | 314 ms | 187 MB | 48 MB | 4 | 1 | 0.2 % | 0.5 % |
| 500 | 580 ms | 350 ms | 140 MB | 72 MB | 4 | 1 | 0.2 % | 0.5 % |
| 5,000 | 726 ms | 779 ms | 284 MB | 261 MB | 4 | 1 | 0.2 % | 0.45 % |
| 5,000, GPUI `uniform_list` (refresh series, 3 runs) | — | 243 ms | — | 59 MB | — | 1 | — | 0.3 % |

**Resident cost, window closed** (500 cards rendered, window closed, sampled 5 s later; median of 3): Electron 89 MB in 3 processes, GPUI 54 MB in 1 process. Both use 0.0 % CPU.

**Refresh** (the whole board replaced 20 times, 250 ms apart, as the agents-board poll does; median and p95 of each run's samples, median of 3 runs; timed from data change to the frame after it paints):

| Cards | Electron | GPUI | Memory after 20 refreshes, Electron | GPUI |
| --- | --- | --- | --- | --- |
| 500 | 33 ms (p95 37) | 37 ms (p95 40) | 196 MB | 75 MB |
| 5,000 | 336 ms (p95 375) | 289 ms (p95 295) | 694 MB | 283 MB |
| 5,000, GPUI `uniform_list` | — | 18 ms (p95 20) | — | 59 MB |

**Reference, the installed `gctrl.app`** (Electron with the React SPA on its default route; median of 3): first window 592 ms, 147 MB in 4 processes, 0.65 % idle CPU. The bundle is 564 MB, of which the Electron framework is 414 MB and the kernel 145 MB. The GPUI benchmark binary is 5.6 MB.

Reading the numbers:

- GPUI rebuilds its element tree every frame, while Chromium keeps its layout. With 5,000 cards built as elements, GPUI loses its launch lead and most of its memory lead. With `uniform_list` it builds only visible rows and stays at 243 ms and 59 MB. [desktop-gpui.md § Views](../../implementation/apps/desktop-gpui.md#views) therefore requires virtualized lists for long lanes and session lists.
- With a window open, GPUI idles at 0.3–0.5 % of a core against Electron's 0.2 %, because its display link runs a frame callback every vsync. With the window closed, both idle at 0.0 %.
- Electron uses more memory at 50 cards (187 MB) than at 500 (140 MB). The ranges are tight in both series (185.6–187.4 MB and 139.3–141.8 MB), so this is reproducible, not noise; the cause is unmeasured.
- Electron's memory after 20 full refreshes at 5,000 cards (694 MB) includes garbage V8 has not yet collected. GPUI's memory does not grow across refreshes.

Limits of the measurement:

- One machine. Memory pressure, display refresh rate and GPU differ on smaller Macs, and none of that is measured here.
- The minimal Electron app renders plain DOM without React; the installed app with React measures 147 MB, above the minimal app's 140 MB.
- The GPUI app compiles its Metal shaders at launch (`runtime_shaders`), so its launch times include shader compilation; release builds precompile shaders.
- The benchmark uses `gpui` 0.2.2. The specified stack, `gpui-component` 0.11 on `gpui-pre` 0.3.14, is unmeasured; the foundation slice re-runs the harness on it.
- `window_ms` (first on-screen window) is in the raw results but omitted above. For GPUI the window server reports the window after its first present, later than `READY`, so launch-to-paint is the comparable figure.

## Consequences

- **Easier:** one app process; no JIT entitlements; kernel and desktop share one language and toolchain; the status item and menus are native AppKit objects.
- **Harder:** desktop and web views diverge; each SPA change that affects a desktop route needs a matching GPUI change until the web mode drops that route. Desktop view tests move from Vitest and Playwright to `#[gpui::test]`. Build machines need full Xcode and the Metal Toolchain. Each `gpui-component` upgrade moves the `gpui-pre` snapshot and can break APIs, so upgrades are deliberate, one per PR.
- **Expensive to reverse:** after cutover deletes `apps/gctrl-desktop/src`, returning to Electron means rebuilding its main process (status item, sidecar, URL scheme, Login Item, vault, updater). The SPA is unaffected, so the renderer side costs nothing to restore.
