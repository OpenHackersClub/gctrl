# gctrl Desktop on GPUI

> [!info] Status: Current desktop app
> The GPUI app is the gctrl desktop app ([#258](https://github.com/OpenHackersClub/gctrl/issues/258)). Decision record: [adr-desktop-gpui.md](adr-desktop-gpui.md). Slices: [ROADMAP § Desktop on GPUI](../../gctrl/ROADMAP.md#desktop-on-gpui--shipped).

gctrl Desktop is a native macOS app written in Rust on [GPUI](https://www.gpui.rs/). It renders every desktop view with GPUI elements, owns the menu-bar status item and the `gctrl://` URL scheme, and supervises the kernel sidecar. It contains no browser engine and no JavaScript runtime. It replaces the Electron build; [adr-desktop-gpui.md](adr-desktop-gpui.md) records the decision. Implementation detail lives in [desktop-gpui.md](../../implementation/apps/desktop-gpui.md).

## Architectural Position

The app is an HTTP client of the kernel, the same role the board SPA plays in the web and cloud modes. It reads and writes only through `http://127.0.0.1:4318/api/*`; the kernel reaches iTerm2, Spaces and the power assertion on its behalf.

```mermaid
flowchart LR
  user([Operator])
  subgraph bundle["gctrl.app bundle"]
    subgraph app["App process · GPUI"]
      views[Views] -->|reads and mutates| client[KernelClient]
      shell[App shell] -->|opens windows at a route| views
      adapters[Platform adapters] -->|menu events, URLs| shell
    end
    sidecar[gctrl-kernel sidecar]
  end
  subgraph mac["macOS"]
    term[iTerm2 and Spaces]
    menubar[Menu bar and Login Items]
  end
  db[(DuckDB and SQLite)]
  feed[Update feed]
  user -->|clicks, keys| views
  user -->|status item menu| menubar
  menubar -->|NSStatusItem, SMAppService| adapters
  client -->|HTTP JSON and SSE| sidecar
  shell -->|spawn, watchdog, SIGTERM| sidecar
  sidecar -->|writes| db
  sidecar -->|AppleScript, hotkeys| term
  shell -.->|checks every 4 h| feed
  classDef accent fill:#dbeafe,stroke:#2563eb,color:#1e3a8a
  classDef store fill:#f3e8ff,stroke:#9333ea,color:#581c87
  classDef muted fill:#f3f4f6,stroke:#9ca3af,color:#374151
  class views,client,shell,adapters accent
  class db store
  class sidecar,term,menubar,feed muted
  style bundle fill:#eff6ff,stroke:#93c5fd
  style app fill:#f8fafc,stroke:#cbd5e1
  style mac fill:#fdf4ff,stroke:#e9d5ff
```

Invariants:

1. The app must reach kernel state only through the kernel HTTP API. It must not open DuckDB or SQLite files, and it must not link any crate under `kernel/`.
2. The app must not call external services (GitHub, Linear, model providers). The kernel drivers own those calls.
3. The app must not implement a capability that a kernel driver owns. Focus, resume, gather, Space switching and prevent-sleep are kernel routes; the app calls them.
4. If a kernel on `127.0.0.1:4318` answers within 1 s at launch and proves it holds the API token, the app must use it and must not spawn the bundled kernel. If a process answers without that proof, the app must not send it the token and must not spawn a second kernel on the port; requests fail with a kernel error until the port is free ([desktop-gpui.md § Kernel Client](../../implementation/apps/desktop-gpui.md#kernel-client)).
5. Local features must work with no network connection. Only the update check uses the network, and launch never waits for it.
6. The desktop app is a deployment target, not an application layer. It adds no `desktop_*` tables and no `/api/desktop/*` routes.
7. The app must launch and be fully usable without a login. Cloud sync and external drivers stay opt-in, configured as in CLI mode.
8. Uninstalling the app must not delete user data. The kernel's data in `~/Library/Application Support/gctrl/` and the vault directory stay user-owned; deleting them is a deliberate user action.

## OS-Native Supervision

1. gctrl Desktop MUST remain a thin distribution and supervision surface. Existing editors, terminals, browsers, Spaces, and monitors MUST remain first-class working surfaces, following [principles.md](../../principles.md#design-principles).
2. The app MAY show task and session progress, target identity, observations, and controls for cancellation or human takeover through shell and kernel contracts [deferred]. Input ownership and recovery MUST remain kernel responsibilities under [computer-use.md](../kernel/computer-use.md).
3. The app MUST NOT implement a parallel computer-use controller or duplicate platform driver capabilities. Native OS integration MUST retain the [driver-macos boundary](../kernel/driver-macos.md).
4. Embedded editor and terminal replacements and browser design mode MUST remain outside this initiative's [product scope](../../gctrl/PRD.md#non-goals). Independent browser automation and visual verification MUST remain available without the desktop app.
5. Remote supervision and independent GUI environments remain [deferred]; the desktop app MUST NOT be described as provisioning machines or supplying GUI isolation merely by arranging windows or Spaces.

## Process Model

| Process | Runs | Lifetime |
| --- | --- | --- |
| App (`gctrl`) | GPUI on the main thread; HTTP and SSE reads on the GPUI background executor | From launch until Quit. Closing the last window keeps the app running in the menu bar. |
| Kernel (`gctrl-kernel`) | Bundled at `Contents/Resources/kernel/gctrl-kernel` | Spawned only when nothing answers on the port; stopped on Quit |

The app is one process and starts no helper processes; the sidecar is the only other process, and only when the app spawns it.

## Components

| Component | Responsibility |
| --- | --- |
| App shell | Launch, quit, windows (most-recently-focused order), application and dock menus, route dispatch, toasts |
| `KernelClient` | Typed requests to `/api/*`, per-request timeouts, SSE subscriptions with `Last-Event-ID` resume |
| Views | One GPUI view per route in [§ Views](#views); state in GPUI entities, refreshed by polling or SSE |
| Platform adapters | Status item, Login Item, URL scheme, vault picker, power fallback, updater |
| Sidecar supervisor | Singleton check, spawn, restart with backoff, stop on quit |

## Views

Every route the board SPA serves on the desktop has a native view, except the deprecated inbox. Routes keep the SPA's path grammar so `gctrl://` links and saved window routes resolve to the same screens.

| Route | View | Kernel API | Refresh |
| --- | --- | --- | --- |
| `/`, `/projects/:key` | Issue board: project selector, kanban columns, drag between columns, issue detail panel, create issue, dispatch | `projects.*`, `issues.*`, `team.recommend`, `team.render` | On mutation |
| `/projects/:key/gantt` | Gantt: time axis, swimlanes, drag a bar to reschedule, unscheduled tray | `gantt.project`, `issues.schedule` | On mutation |
| `/agents` | Agents board: project lanes × state columns, filters, open or resume, gather into a Space, session-map pane with hand-off approval, session search (⌘K or type on the board); drag to Done arrives with the Done overlay ([#241](https://github.com/OpenHackersClub/gctrl/issues/241)) | `agents.*` | Poll every 5 s |
| `/agents/new` | New agent: pick a project and a harness, type the first prompt, start it in a new iTerm2 window | `agents.projects`, `agents.start` | On open |
| `/analytics/:tab` | Overview, Sessions (list, prompts, span tree, live stream), Usage (network), Evals, Contributions | `analytics.*`, `sessions.*`, `net.*`, `contributions.list` | On open; Sessions streams over SSE |
| `/schedule`, `/schedule/:name[/runs/:id]` | KPI strip, routine cards with sparklines, run history, run now, enable and disable | `schedules.*` | Poll every 30 s |
| `/settings/macos-spaces` | Accessibility permission, capability rows, Space names, switch | `macos.*` | Poll every 5 s |
| `/inbox`, `/inbox/:id` | Opens `/agents` ([gctrl-inbox.md](gctrl-inbox.md) is deprecated) | — | — |

## Native Integration

| Surface | Behavior |
| --- | --- |
| Status item | Menu-bar item with the prevent-sleep menu: Keep Mac awake, Awake for 1 hour, Awake for 4 hours, Open gctrl, Quit gctrl. It reads and sets `GET`/`POST /api/macos/power`. When the kernel reports `supported: false`, the app holds its own power assertion and the menu shows that it is in fallback mode. |
| `gctrl://` scheme | The app registers the scheme in `Info.plist`. It accepts only the URL shapes in the allowlist of `apps/gctrl-desktop/native/src/platform/url_scheme.rs`; it forwards focus URLs to `POST /api/comm/focus` and opens inbox URLs at `/agents`. It drops every other URL. |
| Login Item | Registers once per install through `SMAppService`, only from an Applications folder. If the operator removes it in System Settings, the app does not register it again. |
| Vault | When the app spawns the bundled kernel and neither `GCTRL_BOARD_DIR` nor a stored choice names a vault, it shows a folder picker and stores the choice in `~/Library/Application Support/gctrl-desktop/vault-config.json`. |
| Updates | Checks a feed of signed `.zip` releases at launch and every 4 h, and installs a verified release from the same signer after the app quits; dev builds never check. |

## Distribution

1. Releases ship as a notarized, stapled DMG attached to the GitHub Release for each `v*` tag. Gatekeeper accepts the app on first launch without a warning.
2. Installed apps update from the signed-zip feed ([desktop-gpui.md § Updates](../../implementation/apps/desktop-gpui.md#updates)). The GitHub Release carries the same zip and `latest.json`.
3. The Mac App Store is out of scope: the App Sandbox conflicts with a kernel that binds a loopback port and drives other apps, and the store forbids in-app updates.
4. Windows and Linux builds are out of scope ([desktop-gpui.md § Out of Scope](../../implementation/apps/desktop-gpui.md#out-of-scope)).

## Runtime Modes

| Mode | UI | Kernel |
| --- | --- | --- |
| Desktop | Native GPUI views (this spec) | Bundled sidecar or an already-running kernel |
| Local dev web | Board SPA from `apps/gctrl-board/web/` on Vite | Local kernel daemon |
| Cloud | Board SPA served by the Cloudflare Worker | Worker proxies select routes |

The board SPA remains the UI for the web and cloud modes. The desktop app does not bundle or load it.

## Related

- [adr-desktop-gpui.md](adr-desktop-gpui.md): framework decision, options, benchmark
- [desktop-gpui.md](../../implementation/apps/desktop-gpui.md): crate layout, dependencies, adapters, tests, packaging, signing
- [agent-panel.md](agent-panel.md): agents board behavior the `/agents` view implements
- [gctrl-board.md](gctrl-board.md): the board SPA, the UI of the web and cloud modes
- [gctrl-mobile.md](gctrl-mobile.md): mobile companion, a separate codebase that shares only kernel HTTP contracts
- [os.md](../os.md): Unix layer model and dependency direction
