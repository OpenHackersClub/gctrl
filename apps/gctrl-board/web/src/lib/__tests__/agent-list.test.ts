import { describe, expect, it } from "vitest"
import type { AgentRun } from "../../types"
import {
  agentsViewSearch,
  clickSort,
  DEFAULT_SORT,
  LIST_TAB_KEYS,
  LIST_TABS,
  listRows,
  moveSelection,
  parseAgentsView,
  parseLayout,
  revealRow,
  tabCounts,
  tabIncludes,
  visibleRange,
} from "../agent-list"

const at = (hour: number) => `2026-12-01T${String(hour).padStart(2, "0")}:00:00Z`

const run = (overrides: Partial<AgentRun> & { id: string }): AgentRun => ({
  harness: "claude-code",
  native_id: overrides.id.replace(/^[a-z-]+:/, ""),
  title: `Run ${overrides.id}`,
  name: overrides.id,
  project_key: "api",
  cwd: "/workspace/api",
  cwd_exists: true,
  worktree: null,
  git_branch: "main",
  last_prompt: null,
  pr: null,
  cost_usd: null,
  tokens: null,
  model: null,
  started_at: at(7),
  updated_at: at(8),
  headless: false,
  archived: false,
  stale: false,
  live: null,
  state: "resumable",
  resume_command: null,
  ...overrides,
})

const liveIdle = { pid: 7, tty: "/dev/ttys004", status: "idle" as const }
const liveBusy = { pid: 8, tty: null, status: "busy" as const }

/** One run per column, matching desktop `views/agents/tests.rs::five`. */
const five = (): AgentRun[] => [
  run({
    id: "claude:a",
    project_key: "api",
    state: "idle",
    live: liveIdle,
    updated_at: at(8),
    progress: {
      status: "blocked",
      summary: null,
      current_step: "Waiting on a review",
      steps_done: 1,
      steps_total: 4,
    },
  }),
  run({
    id: "claude:b",
    project_key: "web",
    state: "running",
    live: liveBusy,
    updated_at: at(9),
  }),
  run({
    id: "claude:c",
    project_key: "api",
    state: "idle",
    live: liveIdle,
    updated_at: at(10),
  }),
  run({
    id: "claude:d",
    project_key: "cli",
    state: "resumable",
    updated_at: at(11),
  }),
  run({
    id: "claude:e",
    project_key: "web",
    state: "done",
    updated_at: at(12),
  }),
]

const shortIds = (rows: ReturnType<typeof listRows>) =>
  rows.map((r) => r.run.id.replace(/^claude:/, ""))

describe("tabIncludes and tabCounts", () => {
  it("Open includes every column except Done; column tabs match only their column", () => {
    expect(tabIncludes("open", "needs_you")).toBe(true)
    expect(tabIncludes("open", "running")).toBe(true)
    expect(tabIncludes("open", "idle")).toBe(true)
    expect(tabIncludes("open", "resumable")).toBe(true)
    expect(tabIncludes("open", "done")).toBe(false)
    expect(tabIncludes("done", "done")).toBe(true)
    expect(tabIncludes("done", "idle")).toBe(false)
    expect(LIST_TABS.map((t) => LIST_TAB_KEYS[t])).toEqual([
      "open",
      "needs-you",
      "running",
      "idle",
      "resumable",
      "done",
    ])
  })

  it("counts runs per tab over shown projects and respects needsYou", () => {
    const runs = five()
    expect(tabCounts(runs, new Set(), new Set())).toEqual({
      open: 4,
      needs_you: 1,
      running: 1,
      idle: 1,
      resumable: 1,
      done: 1,
    })
    // Hiding `api` drops `a` (needs_you) and `c` (idle).
    expect(tabCounts(runs, new Set(), new Set(["api"]))).toEqual({
      open: 2,
      needs_you: 0,
      running: 1,
      idle: 0,
      resumable: 1,
      done: 1,
    })
    // An inbox request promotes live idle `c` to Needs you.
    expect(tabCounts(runs, new Set(["c"]), new Set())).toEqual({
      open: 4,
      needs_you: 2,
      running: 1,
      idle: 0,
      resumable: 1,
      done: 1,
    })
  })
})

describe("clickSort and listRows", () => {
  it("sorts by a clicked header and reverses on a second click", () => {
    const s1 = clickSort(DEFAULT_SORT, "project")
    expect(s1).toEqual({ key: "project", reversed: false })
    const s2 = clickSort(s1, "project")
    expect(s2).toEqual({ key: "project", reversed: true })
    const s3 = clickSort(s2, "updated")
    expect(s3).toEqual({ key: "updated", reversed: false })
    expect(clickSort(DEFAULT_SORT, "status")).toEqual({ key: "status", reversed: true })
  })

  it("filters by tab and sorts by Status, Project and Updated with reversal", () => {
    const runs = five()
    const empty = new Set<string>()

    // Default: Open tab, Status (urgency then newest first).
    expect(shortIds(listRows(runs, empty, empty, "open", DEFAULT_SORT))).toEqual([
      "a",
      "b",
      "c",
      "d",
    ])
    expect(
      shortIds(listRows(runs, empty, empty, "open", { key: "status", reversed: true })),
    ).toEqual(["d", "c", "b", "a"])

    // Project: alphabetical project, then newest first within each project.
    expect(
      shortIds(listRows(runs, empty, empty, "open", { key: "project", reversed: false })),
    ).toEqual(["c", "a", "d", "b"])
    expect(
      shortIds(listRows(runs, empty, empty, "open", { key: "project", reversed: true })),
    ).toEqual(["b", "d", "a", "c"])

    // Updated: newest first, reversed is oldest first.
    expect(
      shortIds(listRows(runs, empty, empty, "open", { key: "updated", reversed: false })),
    ).toEqual(["d", "c", "b", "a"])
    expect(
      shortIds(listRows(runs, empty, empty, "open", { key: "updated", reversed: true })),
    ).toEqual(["a", "b", "c", "d"])

    // Column tabs and hidden projects.
    expect(shortIds(listRows(runs, empty, empty, "done", DEFAULT_SORT))).toEqual(["e"])
    expect(shortIds(listRows(runs, empty, new Set(["api"]), "open", DEFAULT_SORT))).toEqual([
      "b",
      "d",
    ])
  })

  it("breaks equal timestamps deterministically by run id", () => {
    const runs = [
      run({ id: "claude:z", updated_at: at(10) }),
      run({ id: "claude:a", updated_at: at(10) }),
    ]
    expect(shortIds(listRows(runs, new Set(), new Set(), "open", DEFAULT_SORT))).toEqual(["a", "z"])
  })
})

describe("moveSelection", () => {
  it("moves, clamps to ends, and restarts at the top when unassigned or gone", () => {
    const ids = ["a", "b", "c"]
    expect(moveSelection(ids, null, 1)).toBe("a")
    expect(moveSelection(ids, null, -1)).toBe("a")
    expect(moveSelection(ids, "a", -1)).toBe("a")
    expect(moveSelection(ids, "b", 1)).toBe("c")
    expect(moveSelection(ids, "c", 1)).toBe("c")
    expect(moveSelection(ids, "gone", 1)).toBe("a")
    expect(moveSelection([], "a", 1)).toBeNull()
  })
})

describe("virtualization geometry", () => {
  it("computes visible row bounds with overscan", () => {
    expect(visibleRange(0, 560, 56, 500, 8)).toEqual({ start: 0, end: 18 })
    expect(visibleRange(1120, 560, 56, 500, 8)).toEqual({ start: 12, end: 38 })
    expect(visibleRange(27_500, 560, 56, 500, 8)).toEqual({ start: 483, end: 500 })
  })

  it("reveals offscreen rows without scrolling past row top on zero or tiny viewports", () => {
    // Row 0 is already visible.
    expect(revealRow(0, 56, 0, 400, 32)).toBe(0)
    // Row 6 extends below 400px viewport (32 + 6*56 + 56 = 424 > 400 -> scroll to 24).
    expect(revealRow(6, 56, 0, 400, 32)).toBe(24)
    // Scrolling back up to row 0 when scrollTop is 120 moves to 0.
    expect(revealRow(0, 56, 120, 400, 32)).toBe(0)
    // Zero-height viewport (unmeasured DOM in tests) leaves scrollTop unchanged.
    expect(revealRow(3, 56, 0, 0, 32)).toBe(0)
    // Viewport smaller than header + rowHeight never scrolls past row top.
    expect(revealRow(0, 56, 0, 40, 32)).toBe(0)
  })
})

describe("URL and stored layout parsing", () => {
  it("parses valid layouts and ignores unknown values", () => {
    expect(parseLayout("kanban")).toBe("kanban")
    expect(parseLayout("list")).toBe("list")
    expect(parseLayout("grid")).toBeNull()
    expect(parseLayout(null)).toBeNull()
  })

  it("gives URL precedence over stored layout, falling back to kanban", () => {
    expect(parseAgentsView("", null)).toEqual({
      layout: "kanban",
      tab: "open",
      sort: DEFAULT_SORT,
    })
    expect(parseAgentsView("", "list")).toEqual({
      layout: "list",
      tab: "open",
      sort: DEFAULT_SORT,
    })
    expect(parseAgentsView("?layout=kanban", "list")).toEqual({
      layout: "kanban",
      tab: "open",
      sort: DEFAULT_SORT,
    })
    expect(parseAgentsView("?layout=list&tab=needs-you&sort=-project", "kanban")).toEqual({
      layout: "list",
      tab: "needs_you",
      sort: { key: "project", reversed: true },
    })
    expect(parseAgentsView("?layout=bogus&tab=bogus&sort=-bogus", null)).toEqual({
      layout: "kanban",
      tab: "open",
      sort: DEFAULT_SORT,
    })
  })

  it("serializes layout, non-default list tab/sort, and preserves unrelated params", () => {
    expect(
      agentsViewSearch({ layout: "list", tab: "open", sort: DEFAULT_SORT }, "?view=board"),
    ).toBe("?view=board&layout=list")
    expect(
      agentsViewSearch(
        { layout: "list", tab: "needs_you", sort: { key: "updated", reversed: true } },
        "",
      ),
    ).toBe("?layout=list&tab=needs-you&sort=-updated")
    expect(
      agentsViewSearch(
        { layout: "kanban", tab: "running", sort: { key: "project", reversed: false } },
        "?layout=list&tab=running&sort=project&view=board",
      ),
    ).toBe("?layout=kanban&view=board")
  })
})
