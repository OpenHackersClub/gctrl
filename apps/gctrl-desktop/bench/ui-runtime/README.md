# UI-runtime benchmark

Cold start, memory and idle CPU of the same agents-board screen in Electron and in GPUI, plus the installed `gctrl.app` as a reference. Results and their reading live in [adr-desktop-gpui.md § Benchmark](../../../../vault/specs/architecture/apps/adr-desktop-gpui.md#benchmark).

## Targets

| Target | What runs |
| --- | --- |
| `electron-min` | `electron/main.cjs`: one `BrowserWindow`, the fixture rendered as plain DOM by `electron/render.js` (no React) |
| `gpui-min` | `gpui/`: one GPUI window, the same lanes and cards as GPUI elements, nothing virtualized |
| `gctrl-app` | `/Applications/gctrl.app` as installed, on its default route. It has no paint hook, so only `window_ms` and the resource metrics apply. |

Both minimal targets read a synthetic fixture from `fixture.py`: N runs over 8 projects and 5 state columns. No kernel is involved.

## Metrics

| Field | Meaning |
| --- | --- |
| `window_ms` | Exec to the first on-screen layer-0 window owned by the app's PID, polled every 2 ms by `winwait.swift` |
| `ready_ms` | Exec to the app's `READY` line, printed on the frame after the first frame that shows the cards (Electron: two `requestAnimationFrame`s; GPUI: `Window::on_next_frame`) |
| `footprint_mb` | Sum of `phys_footprint` (`footprint -f bytes`) over the app's process tree, 5 s after `READY` |
| `rss_mb` | Sum of RSS over the same processes; counts shared pages once per process |
| `idle_cpu_pct` | CPU time of the tree over the next 20 s, as % of one core |
| `procs` | Processes in the tree |
| `update_ms`, `update_p95_ms` | With `--updates K`: median and p95 over K full re-renders, 250 ms apart, each from data change to the frame after it paints. Resource metrics are then sampled after the updates. |

| Flag | Effect |
| --- | --- |
| `--updates K` | Replace the whole board K times after the first paint, as an agents-board poll does |
| `--virtual` | `gpui-min` only: render through one `uniform_list` of rows, so only visible rows are built |
| `--close` | Close the window after the run; the app keeps running, as a menu-bar app does with no window. Resource metrics are sampled 5 s later. |

## Run

```sh
# Electron: install the desktop package's dependencies first
pnpm install --filter ./apps/gctrl-desktop
# GPUI: full Xcode; runtime_shaders avoids the Metal Toolchain download
(cd gpui && cargo build --release)

python3 run.py --target electron-min --n 500 --runs 5 --out results/electron-min-n500.json
python3 run.py --target gpui-min     --n 500 --runs 5 --out results/gpui-min-n500.json
python3 run.py --target gpui-min --virtual --n 5000 --runs 3 --updates 20 --out results/gpui-min-virtual-n5000-updates.json
python3 run.py --target electron-min --n 500 --runs 3 --close --out results/electron-min-n500-closed.json
python3 run.py --target gctrl-app    --runs 3 --out results/gctrl-app.json   # quit gctrl.app first
```

Each run opens a window on the current Space for about 30 s. `results/` holds the committed runs the ADR quotes.
