// @vitest-environment happy-dom
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { api } from "../api/client"
import { useAgents } from "../hooks/useAgents"
import type { AgentRun, SessionMap } from "../types"
import { AgentsPage } from "./AgentsPage"

vi.mock("../hooks/useAgents", () => ({ useAgents: vi.fn() }))

const run = (id: string): AgentRun => ({
  id, native_id: id, harness: "codex", title: id, name: id,
  project_key: "api", cwd: "/workspace/api", cwd_exists: true,
  worktree: null, git_branch: null, last_prompt: null, pr: null,
  cost_usd: null, tokens: null, model: null,
  started_at: new Date().toISOString(), updated_at: new Date().toISOString(),
  headless: false, archived: false, stale: false,
  live: { pid: 7, tty: "/dev/ttys004", status: "idle" },
  state: "idle", resume_command: null,
})
const map: SessionMap = {
  source: "kernel", steps: [], refs: [], reports: [],
  handoffs: [{ n: 1, who: "operator", type: "signoff", action: "Merge change" }],
}
const a = run("codex:a")
const b = run("codex:b")
let container: HTMLDivElement
let root: Root
const pane = () => container.querySelector('[data-testid="agent-detail-pane"]')
const click = async (testId: string) => {
  const target = container.querySelector<HTMLElement>(`[data-testid="${testId}"]`)
  expect(target).not.toBeNull()
  await act(async () => target?.click())
}

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true)
  window.localStorage.clear()
  container = document.createElement("div")
  document.body.append(container)
  root = createRoot(container)
  vi.mocked(useAgents).mockReturnValue({
    data: { generated_at: "now", runs: [a, b], hidden: { headless: 0, stale: 0 } },
    messages: [], loading: false, error: null, refresh: vi.fn(),
  })
  await act(async () => root.render(<AgentsPage onToast={vi.fn()} />))
})

afterEach(async () => {
  await act(async () => root.unmount())
  container.remove()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

it("clears the previous run's map while the next detail request is pending or fails", async () => {
  let rejectNext: (error: Error) => void = () => {}
  vi.spyOn(api.agents, "get").mockResolvedValueOnce({ ...a, map }).mockImplementationOnce(
    () => new Promise((_resolve, reject) => { rejectNext = reject }),
  )
  await click(`agent-card-${a.id}`)
  expect(pane()?.textContent).toContain("Merge change")
  await click(`agent-card-${b.id}`)
  expect(pane()?.textContent).not.toContain("Merge change")
  expect(pane()?.querySelector('[data-testid="approve-1"]')).toBeNull()
  await act(async () => rejectNext(new Error("detail unavailable")))
  expect(pane()?.textContent).toContain("detail unavailable")
  expect(pane()?.textContent).not.toContain("Merge change")
})

it("keeps sent approvals separate when two runs have identical numbered rows", async () => {
  vi.spyOn(api.agents, "get").mockImplementation(async (id) => ({ ...(id === a.id ? a : b), map }))
  vi.spyOn(api.agents, "approve").mockResolvedValue({ action: "typed" })
  await click(`agent-card-${a.id}`)
  await click("approve-1")
  expect(pane()?.textContent).toContain("sent ✓")
  await click(`agent-card-${b.id}`)
  expect(pane()?.textContent).not.toContain("sent ✓")
  await click("approve-1")
  expect(vi.mocked(api.agents.approve).mock.calls[1][0]).toBe(b.id)
})

it("does not carry an in-flight approval into another run", async () => {
  vi.spyOn(api.agents, "get").mockImplementation(async (id) => ({ ...(id === a.id ? a : b), map }))
  let finish: () => void = () => {}
  vi.spyOn(api.agents, "approve").mockImplementationOnce(
    () => new Promise((resolve) => { finish = () => resolve({ action: "typed" }) }),
  )
  await click(`agent-card-${a.id}`)
  await click("approve-1")
  await click(`agent-card-${b.id}`)
  const button = pane()?.querySelector<HTMLButtonElement>('[data-testid="approve-1"]')
  expect(button?.disabled).toBe(false)
  await act(async () => finish())
  expect(pane()?.textContent).not.toContain("sent ✓")
})
