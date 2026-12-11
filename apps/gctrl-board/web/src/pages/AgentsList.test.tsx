// @vitest-environment happy-dom
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { api } from "../api/client"
import { useAgents } from "../hooks/useAgents"
import { LAYOUT_KEY } from "../lib/agent-list"
import type { AgentRun, AgentRunsResponse, InboxMessage, SessionMap } from "../types"
import { AgentsPage } from "./AgentsPage"

vi.mock("../hooks/useAgents", () => ({ useAgents: vi.fn() }))

const at = (hour: number) => `2026-12-01T${String(hour).padStart(2, "0")}:00:00Z`

const makeRun = (overrides: Partial<AgentRun> & { id: string }): AgentRun => ({
  harness: "claude-code",
  native_id: overrides.id.replace(/^[a-z-]+:/, ""),
  title: `Title ${overrides.id}`,
  name: overrides.id,
  project_key: "api",
  cwd: "/workspace/api",
  cwd_exists: true,
  worktree: null,
  git_branch: "feat/list",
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
const liveBusy = { pid: 8, tty: "/dev/ttys005", status: "busy" as const }

const five = (): AgentRun[] => [
  makeRun({
    id: "claude:a",
    name: "s-review",
    worktree: "wt-a",
    goal: "Unblock billing check",
    project_key: "api",
    state: "idle",
    live: liveIdle,
    updated_at: at(8),
    cost_usd: 1.25,
    pr: { number: 42, url: "https://github.com/acme/api/pull/42", repository: "acme/api" },
    progress: {
      status: "blocked",
      summary: null,
      current_step: "Waiting on a review",
      steps_done: 1,
      steps_total: 4,
    },
  }),
  makeRun({
    id: "codex:b",
    harness: "codex",
    project_key: "web",
    state: "running",
    live: liveBusy,
    tokens: 18_400,
    updated_at: at(9),
  }),
  makeRun({
    id: "claude:c",
    project_key: "api",
    state: "idle",
    live: liveIdle,
    updated_at: at(10),
  }),
  makeRun({
    id: "hermes:d",
    harness: "hermes",
    project_key: "cli",
    state: "resumable",
    updated_at: at(11),
  }),
  makeRun({
    id: "pi:e",
    harness: "pi",
    project_key: "web",
    state: "done",
    updated_at: at(12),
  }),
]

const sampleMap: SessionMap = {
  source: "kernel",
  goal: "Unblock billing check",
  steps: [],
  refs: [],
  reports: [],
  handoffs: [{ n: 1, who: "operator", type: "signoff", action: "Approve schema" }],
}

let container: HTMLDivElement
let root: Root

const mockAgents = (
  runs: AgentRun[],
  extra?: { messages?: InboxMessage[]; gather_queue?: string[] },
) => {
  const data: AgentRunsResponse = {
    generated_at: "2026-12-01T12:30:00Z",
    runs,
    hidden: { headless: 0, stale: 0 },
    gather_queue: extra?.gather_queue,
  }
  vi.mocked(useAgents).mockReturnValue({
    data,
    messages: extra?.messages ?? [],
    loading: false,
    error: null,
    refresh: vi.fn(),
  })
}

const renderPage = async (onToast = vi.fn()) => {
  await act(async () => root.render(<AgentsPage onToast={onToast} />))
}

const click = async (testId: string) => {
  const target = container.querySelector<HTMLElement>(`[data-testid="${testId}"]`)
  expect(target).not.toBeNull()
  await act(async () => target?.click())
}

const press = async (key: string) => {
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }))
  })
}

const rowIds = () =>
  Array.from(container.querySelectorAll<HTMLElement>("[data-list-row]")).map((el) =>
    (el.dataset.listRow ?? "").replace(/^[a-z-]+:/, ""),
  )

const cursorRow = () =>
  container.querySelector<HTMLElement>('[data-list-row][data-cursor="true"]')?.dataset.listRow ??
  null

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true)
  window.localStorage.clear()
  window.history.replaceState(null, "", "/agents")
  container = document.createElement("div")
  document.body.append(container)
  root = createRoot(container)
  mockAgents(five(), { gather_queue: ["codex:b"] })
})

afterEach(async () => {
  await act(async () => root.unmount())
  container.remove()
  window.history.replaceState(null, "", "/agents")
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe("AgentsPage list layout", () => {
  it("switches between Kanban and List, persisting to localStorage and the URL", async () => {
    await renderPage()
    expect(container.querySelector('[data-testid="agents-board"]')).not.toBeNull()
    expect(container.querySelector('[data-testid="agents-list"]')).toBeNull()

    await click("agents-layout-list")
    expect(container.querySelector('[data-testid="agents-list"]')).not.toBeNull()
    expect(container.querySelector('[data-testid="agents-board"]')).toBeNull()
    expect(window.localStorage.getItem(LAYOUT_KEY)).toBe("list")
    expect(window.location.search).toContain("layout=list")

    // Re-mounting at bare /agents restores the stored List layout and reflects it in the URL.
    await act(async () => root.unmount())
    window.history.replaceState(null, "", "/agents")
    root = createRoot(container)
    await renderPage()
    expect(container.querySelector('[data-testid="agents-list"]')).not.toBeNull()
    expect(window.location.search).toContain("layout=list")

    // Switching back to Kanban updates storage and URL, and popstate restores List.
    await click("agents-layout-kanban")
    expect(window.localStorage.getItem(LAYOUT_KEY)).toBe("kanban")
    expect(window.location.search).toContain("layout=kanban")
    expect(container.querySelector('[data-testid="agents-board"]')).not.toBeNull()

    window.history.replaceState(null, "", "/agents?layout=list")
    await act(async () => window.dispatchEvent(new PopStateEvent("popstate")))
    expect(container.querySelector('[data-testid="agents-list"]')).not.toBeNull()
  })

  it("renders row fields, counts every column tab, and filters rows by tab", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    await renderPage()

    expect(container.querySelector('[data-testid="agents-tab-open"]')?.textContent).toContain("4")
    expect(container.querySelector('[data-testid="agents-tab-needs-you"]')?.textContent).toContain("1")
    expect(container.querySelector('[data-testid="agents-tab-running"]')?.textContent).toContain("1")
    expect(container.querySelector('[data-testid="agents-tab-idle"]')?.textContent).toContain("1")
    expect(container.querySelector('[data-testid="agents-tab-resumable"]')?.textContent).toContain("1")
    expect(container.querySelector('[data-testid="agents-tab-done"]')?.textContent).toContain("1")

    expect(rowIds()).toEqual(["a", "b", "c", "d"])

    // Verify all required fields appear on row a and gather queue appears on row b.
    const rowA = container.querySelector('[data-testid="agent-row-claude:a"]')
    expect(rowA?.textContent).toContain("Needs you")
    expect(rowA?.textContent).toContain("CC")
    expect(rowA?.textContent).toContain("s-review")
    expect(rowA?.textContent).toContain("[/wt-a]")
    expect(rowA?.textContent).toContain("Unblock billing check")
    expect(rowA?.textContent).toContain("api")
    expect(rowA?.textContent).toContain("blocked")
    expect(rowA?.textContent).toContain("Waiting on a review")
    expect(rowA?.textContent).toContain("1/4")
    expect(rowA?.textContent).toContain("feat/list")
    expect(rowA?.textContent).toContain("#42")
    expect(rowA?.textContent).toContain("$1.25")

    const rowB = container.querySelector('[data-testid="agent-row-codex:b"]')
    expect(rowB?.textContent).toContain("18.4k tok")
    expect(rowB?.textContent).toContain("waiting to move")

    for (const [tab, expected] of [
      ["needs-you", ["a"]],
      ["running", ["b"]],
      ["idle", ["c"]],
      ["resumable", ["d"]],
      ["done", ["e"]],
      ["open", ["a", "b", "c", "d"]],
    ] as const) {
      await click(`agents-tab-${tab}`)
      expect(rowIds()).toEqual(expected)
    }
  })

  it("sorts by Status, Project and Updated headers and reverses on a second click", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    await renderPage()

    expect(rowIds()).toEqual(["a", "b", "c", "d"])

    await click("agents-sort-project")
    expect(rowIds()).toEqual(["c", "a", "d", "b"])
    expect(window.location.search).toContain("sort=project")

    await click("agents-sort-project")
    expect(rowIds()).toEqual(["b", "d", "a", "c"])
    expect(window.location.search).toContain("sort=-project")

    await click("agents-sort-updated")
    expect(rowIds()).toEqual(["d", "c", "b", "a"])

    await click("agents-sort-updated")
    expect(rowIds()).toEqual(["a", "b", "c", "d"])

    await click("agents-sort-status")
    expect(rowIds()).toEqual(["a", "b", "c", "d"])

    await click("agents-sort-status")
    expect(rowIds()).toEqual(["d", "c", "b", "a"])
  })

  it("applies Projects, headless and stale filters to list rows and tab counts", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    await renderPage()

    await click("project-filter")
    await click("project-option-api")
    expect(rowIds()).toEqual(["b", "d"])
    expect(container.querySelector('[data-testid="agents-tab-open"]')?.textContent).toContain("2")

    // Close project filter before testing headless and stale toggles.
    await press("Escape")
    await click("toggle-headless")
    expect(vi.mocked(useAgents)).toHaveBeenLastCalledWith({
      includeHeadless: true,
      includeStale: false,
    })

    await click("toggle-stale")
    expect(vi.mocked(useAgents)).toHaveBeenLastCalledWith({
      includeHeadless: true,
      includeStale: true,
    })
  })

  it("opens the session-map pane on row click and opens iTerm2 without opening the pane", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    const onToast = vi.fn()
    vi.spyOn(api.agents, "get").mockResolvedValue({ ...five()[0], map: sampleMap })
    vi.spyOn(api.agents, "open").mockResolvedValue({ action: "focused", detail: "iTerm2" })
    await renderPage(onToast)

    await click("agent-row-iterm-claude:c")
    expect(api.agents.open).toHaveBeenCalledWith("claude:c")
    expect(container.querySelector('[data-testid="agent-detail-pane"]')).toBeNull()
    expect(onToast).toHaveBeenCalledWith("Focused iTerm2", "success")

    await click("agent-row-claude:a")
    expect(container.querySelector('[data-testid="agent-detail-pane"]')?.textContent).toContain(
      "Approve schema",
    )
  })

  it("moves selection with ArrowUp/ArrowDown, clamps to bounds, and opens pane on Enter", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    vi.spyOn(api.agents, "get").mockImplementation(async (id) => ({
      ...(five().find((r) => r.id === id) ?? five()[0]),
      map: sampleMap,
    }))
    await renderPage()

    expect(cursorRow()).toBeNull()
    await press("ArrowDown")
    expect(cursorRow()).toBe("claude:a")
    await press("ArrowDown")
    await press("ArrowDown")
    expect(cursorRow()).toBe("claude:c")
    await press("ArrowUp")
    expect(cursorRow()).toBe("codex:b")
    await press("ArrowUp")
    await press("ArrowUp")
    expect(cursorRow()).toBe("claude:a")

    for (let i = 0; i < 6; i += 1) await press("ArrowDown")
    expect(cursorRow()).toBe("hermes:d")

    expect(container.querySelector('[data-testid="agent-detail-pane"]')).toBeNull()
    await press("Enter")
    expect(api.agents.get).toHaveBeenCalledWith("hermes:d")
    expect(
      container.querySelector('[data-testid="agent-detail-slot"]')?.getAttribute("aria-hidden"),
    ).toBe("false")

    // Pressing Enter again on the inspected row keeps the pane open.
    await press("Enter")
    expect(
      container.querySelector('[data-testid="agent-detail-slot"]')?.getAttribute("aria-hidden"),
    ).toBe("false")
  })

  it("toggles rows for Gather in select mode without opening the detail pane", async () => {
    window.history.replaceState(null, "", "/agents?layout=list")
    await renderPage()

    await click("agents-select")
    await click("agent-row-claude:a")
    await click("agent-row-claude:c")
    expect(container.querySelector('[data-testid="gather-open"]')?.textContent).toContain(
      "Gather 2 into a Space…",
    )
    expect(container.querySelector('[data-testid="agent-detail-pane"]')).toBeNull()

    await click("agent-row-claude:a")
    expect(container.querySelector('[data-testid="gather-open"]')?.textContent).toContain(
      "Gather 1 into a Space…",
    )
  })

  it("virtualizes hundreds of runs so only the viewport slice mounts in the DOM", async () => {
    const many = Array.from({ length: 400 }, (_, i) =>
      makeRun({
        id: `codex:r-${String(i).padStart(3, "0")}`,
        harness: "codex",
        state: "idle",
        live: liveIdle,
        updated_at: `2026-12-01T10:${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}Z`,
      }),
    )
    mockAgents(many)
    window.history.replaceState(null, "", "/agents?layout=list")
    await renderPage()

    expect(container.querySelector('[data-testid="agents-tab-open"]')?.textContent).toContain("400")
    const mountedRows = container.querySelectorAll("[data-list-row]").length
    expect(mountedRows).toBeGreaterThan(0)
    expect(mountedRows).toBeLessThan(60)
  })
})
