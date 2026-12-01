"""UI-runtime benchmark: cold start, memory and idle CPU per target.

Usage:
  python3 run.py --target electron-min|gpui-min|egui-min|dioxus-desktop|dioxus-native|gctrl-app --n 500 --runs 5 [--updates K] [--virtual] [--close] [--out results.json]

Per run:
  window_ms   exec -> first on-screen layer-0 window owned by the app (winwait)
  ready_ms    exec -> app prints `READY <epoch_ms>` after painting the fixture
              (minimal apps only; the installed gctrl.app has no hook)
  footprint   sum of phys_footprint over the app's process tree, 5 s after ready
  rss         sum of RSS over the same processes
  idle_cpu    CPU seconds the tree uses over the next 20 s, as % of one core
  procs       number of processes in the tree. For dioxus-desktop this adds
              the WKWebView XPC processes (com.apple.WebKit.*) that start
              after launch: launchd spawns them, so they are not children
  update_ms   with --updates K: median and p95 of K full re-renders, each timed
              from data change to the frame after it paints; footprint, rss and
              idle_cpu are then sampled after the updates finish
  --virtual   gpui-min and egui-min: render the board through one virtualized
              list of rows (uniform_list, ScrollArea::show_rows)
  --close     the app closes its window after the run and keeps running;
              footprint, rss, idle_cpu and procs are sampled 5 s after that,
              the state a menu-bar app spends most of its time in
"""

import argparse
import json
import os
import re
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO_DESKTOP = HERE.parent.parent
# The electron-min target's own Electron (`electron/package.json`), or ELECTRON_BIN.
ELECTRON = Path(os.environ.get("ELECTRON_BIN", HERE / "electron/node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"))
GPUI_BIN = HERE / "gpui/target/release/gpui-bench"
EGUI_BIN = HERE / "egui/target/release/egui-bench"
DIOXUS_DESKTOP = HERE / "dioxus/target/desktop/release/dioxus-bench"
DIOXUS_NATIVE = HERE / "dioxus/target/native/release/dioxus-bench"
WEBVIEW_TARGETS = {"dioxus-desktop"}
GCTRL_APP = Path("/Applications/gctrl.app/Contents/MacOS/gctrl")
# The GPUI app built with `--features bench` (desktop-gpui.md § Performance Budgets).
GCTRL_GPUI = Path(os.environ.get("GCTRL_GPUI_BIN", HERE.parent.parent / "native/target/release/gctrl"))
SETTLE_S = 5
IDLE_S = 20


def now_ms() -> int:
    return int(time.time() * 1000)


def tree(pid: int) -> list[int]:
    pids, frontier = [pid], [pid]
    while frontier:
        out = subprocess.run(["pgrep", "-P", str(frontier.pop())], capture_output=True, text=True).stdout
        kids = [int(x) for x in out.split()]
        pids += kids
        frontier += kids
    return pids


def webkit_pids() -> set[int]:
    out = subprocess.run(["ps", "-axww", "-o", "pid=,comm="], capture_output=True, text=True).stdout
    pids = set()
    for line in out.splitlines():
        pid, _, comm = line.strip().partition(" ")
        if "com.apple.WebKit." in comm:
            pids.add(int(pid))
    return pids


def footprint_bytes(pid: int) -> int:
    out = subprocess.run(
        ["footprint", "-f", "bytes", "--noCategories", "-p", str(pid)], capture_output=True, text=True
    ).stdout
    m = re.search(r"phys_footprint:\s+(\d+)\s*B", out)
    return int(m.group(1)) if m else 0


def ps_field(pids: list[int], field: str) -> list[str]:
    out = subprocess.run(["ps", "-o", f"{field}=", "-p", ",".join(map(str, pids))], capture_output=True, text=True).stdout
    return out.split()


def cpu_seconds(pids: list[int]) -> float:
    total = 0.0
    for t in ps_field(pids, "time"):
        parts = t.split(":")
        total += sum(float(p) * 60**i for i, p in enumerate(reversed(parts)))
    return total


def command(target: str, fixture_dir: Path, updates: int, virtual: bool, close: bool) -> list[str]:
    flag = [f"--updates={updates}"] if updates else []
    flag += ["--close"] if close else []
    if target == "electron-min":
        return [str(ELECTRON), str(HERE / "electron/main.cjs"), *flag, str(fixture_dir)]
    if target == "gpui-min":
        return [str(GPUI_BIN), *flag, *(["--virtual"] if virtual else []), str(fixture_dir / "fixture.json")]
    if target == "egui-min":
        return [str(EGUI_BIN), *flag, *(["--virtual"] if virtual else []), str(fixture_dir / "fixture.json")]
    if target == "dioxus-desktop":
        return [str(DIOXUS_DESKTOP), *flag, str(fixture_dir / "fixture.json")]
    if target == "dioxus-native":
        return [str(DIOXUS_NATIVE), *flag, str(fixture_dir / "fixture.json")]
    if target == "gctrl-app":
        return [str(GCTRL_APP)]
    if target == "gctrl-gpui":
        return [str(GCTRL_GPUI), "--route", "/agents", *flag, "--bench-fixture", str(fixture_dir / "fixture.json")]
    raise SystemExit(f"unknown target {target}")


def percentile(vals: list[float], q: float) -> float:
    vals = sorted(vals)
    return vals[min(len(vals) - 1, int(round(q * (len(vals) - 1))))]


def one_run(target: str, fixture_dir: Path, updates: int, virtual: bool = False, close: bool = False) -> dict:
    winwait = HERE / ".build/winwait"
    webkit_before = webkit_pids() if target in WEBVIEW_TARGETS else set()
    start = now_ms()
    proc = subprocess.Popen(command(target, fixture_dir, updates, virtual, close), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
    ww = subprocess.Popen([str(winwait), str(proc.pid), "30000"], stdout=subprocess.PIPE, text=True)

    ready: dict = {}

    def read_stdout() -> None:
        for line in proc.stdout:
            if line.startswith("READY ") and "ts" not in ready:
                ready["ts"] = int(line.split()[1])
            elif line.startswith("UPDATES "):
                ready["updates"] = json.loads(line[len("UPDATES "):])
            elif line.startswith("CLOSED "):
                ready["closed"] = int(line.split()[1])

    threading.Thread(target=read_stdout, daemon=True).start()
    win_out, _ = ww.communicate(timeout=40)
    window_ms = int(win_out.strip()) - start if win_out.strip() else None

    deadline = time.time() + 30
    if target != "gctrl-app":
        while "ts" not in ready and time.time() < deadline:
            time.sleep(0.01)
    else:
        time.sleep(3)  # no paint hook: give the SPA time to load and fetch
    ready_ms = ready["ts"] - start if "ts" in ready else None
    if updates:
        deadline = time.time() + 120
        while "updates" not in ready and time.time() < deadline:
            time.sleep(0.05)
    if close:
        deadline = time.time() + 60
        while "closed" not in ready and time.time() < deadline:
            time.sleep(0.05)

    time.sleep(SETTLE_S)
    webview = sorted(webkit_pids() - webkit_before) if target in WEBVIEW_TARGETS else []
    pids = tree(proc.pid) + webview
    foot = sum(footprint_bytes(p) for p in pids)
    rss = sum(int(x) for x in ps_field(pids, "rss")) * 1024
    cpu0 = cpu_seconds(pids)
    time.sleep(IDLE_S)
    pids_after = tree(proc.pid) + [p for p in webview if p in webkit_pids()]
    cpu1 = cpu_seconds(pids_after)

    for p in reversed(pids_after):
        try:
            os.kill(p, signal.SIGTERM)
        except ProcessLookupError:
            pass
    try:
        proc.wait(timeout=10)
    except subprocess.TimeoutExpired:
        proc.kill()
    time.sleep(1.5)

    samples = ready.get("updates") or []
    extra = (
        {"update_ms": round(statistics.median(samples), 1), "update_p95_ms": round(percentile(samples, 0.95), 1)}
        if updates and samples
        else {}
    )
    return {
        **extra,
        "window_ms": window_ms,
        "ready_ms": ready_ms,
        "footprint_mb": round(foot / 2**20, 1),
        "rss_mb": round(rss / 2**20, 1),
        "idle_cpu_pct": round((cpu1 - cpu0) / IDLE_S * 100, 2),
        "procs": len(pids),
    }


def median(vals: list) -> object:
    vals = [v for v in vals if v is not None]
    return statistics.median(vals) if vals else None


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--target", required=True)
    ap.add_argument("--n", type=int, default=500)
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--updates", type=int, default=0)
    ap.add_argument("--virtual", action="store_true")
    ap.add_argument("--close", action="store_true")
    ap.add_argument("--out")
    a = ap.parse_args()

    build = HERE / ".build"
    build.mkdir(exist_ok=True)
    if not (build / "winwait").exists():
        subprocess.run(["swiftc", "-O", str(HERE / "winwait.swift"), "-o", str(build / "winwait")], check=True)

    fixture_dir = Path(tempfile.mkdtemp(prefix="gctrl-bench-"))
    subprocess.run([sys.executable, str(HERE / "fixture.py"), str(a.n), str(fixture_dir)], check=True)

    runs = []
    for i in range(a.runs):
        r = one_run(a.target, fixture_dir, a.updates, a.virtual, a.close)
        print(json.dumps({"run": i + 1, **r}), flush=True)
        runs.append(r)

    summary = {k: median([r.get(k) for r in runs]) for k in runs[0]}
    result = {"target": a.target, "n": a.n, "updates": a.updates, "virtual": a.virtual, "close": a.close, "runs": runs, "median": summary}
    print(json.dumps({"median": summary}))
    if a.out:
        Path(a.out).write_text(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
