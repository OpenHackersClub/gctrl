"""Write a synthetic agents-board fixture: N runs across 8 projects.

Usage: python3 fixture.py <n> <out_dir>
Writes <out_dir>/fixture.json and <out_dir>/fixture.js (the same array as
`window.FIXTURE`, for the Electron page, which loads it with a script tag).
"""

import json
import sys
from pathlib import Path

HARNESSES = ["claude-code", "codex", "hermes", "pi"]
STATES = ["needs_you", "running", "idle", "resumable", "done"]
PROJECTS = [f"project-{i}" for i in range(1, 9)]
WORDS = (
    "refactor scheduler retry queue add typed errors to the driver wire the "
    "session map into the pane fix focus on another space bench startup and "
    "memory write the spec for native rendering"
).split()


def run(i: int) -> dict:
    words = [WORDS[(i * 7 + k * 3) % len(WORDS)] for k in range(9)]
    return {
        "id": f"claude:{i:08d}-0000-4000-8000-000000000000",
        "harness": HARNESSES[i % len(HARNESSES)],
        "project_key": PROJECTS[i % len(PROJECTS)],
        "state": STATES[(i // 3) % len(STATES)],
        "title": f"Run {i:04d}: " + " ".join(words),
        "goal": "Goal: " + " ".join(reversed(words)),
        "cwd": f"/work/{PROJECTS[i % len(PROJECTS)]}/wt-{i % 13}",
        "updated_at": f"2026-11-{1 + i % 28:02d}T{i % 24:02d}:{i % 60:02d}:00Z",
        "tokens": 1000 + (i * 7919) % 2_000_000,
    }


def main() -> None:
    n = int(sys.argv[1])
    out = Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    runs = [run(i) for i in range(n)]
    (out / "fixture.json").write_text(json.dumps(runs))
    (out / "fixture.js").write_text("window.FIXTURE = " + json.dumps(runs) + ";\n")


if __name__ == "__main__":
    main()
