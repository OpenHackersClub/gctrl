// @vitest-environment happy-dom
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { api } from "../api/client"
import { AGENTS_POLL_MS } from "../hooks/useAgents"
import type { AgentGraphResponse, AgentTaskGraph } from "../lib/agent-graph"
import type { AgentRun } from "../types"
import { AgentsPage } from "./AgentsPage"

const run = (id: string): AgentRun =>
  ({ id, name: id, title: id, project_key: "api", harness: "claude", state: "idle" }) as unknown as AgentRun
const recent = new Date().toISOString()
const graph: AgentGraphResponse = {
  generated_at: recent, complete: true, unresolved: 0, agents: [],
  runs: [run("claude:a"), run("claude:b")],
  edges: [{ from: "claude:a", to: "claude:b", kind: "message", count: 2, first_at: recent, last_at: recent, summary: "Hold" }],
}
const tasks: AgentTaskGraph = {
  id: "claude:a", complete: true, truncated: { tasks: 0, subagents: 0 },
  nodes: [
    { id: "g", kind: "goal", label: "Ship it" },
    { id: "s1", kind: "step", label: "Write tests", status: "done" },
  ],
  edges: [{ from: "g", to: "s1", kind: "step" }],
  captures: [{ id: "p.1", node: "s1", source: "posted", label: "shot", media_type: "image/gif" }],
}

let container: HTMLDivElement
let root: Root
const q = (id: string) => container.querySelector<HTMLElement>(`[data-testid="${id}"]`)
const flush = () => act(async () => { await Promise.resolve() })
const render = async (el: React.ReactElement) => {
  await act(async () => root.render(el))
  await flush()
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true)
  container = document.createElement("div")
  document.body.append(container)
  root = createRoot(container)
})
afterEach(async () => {
  await act(async () => root.unmount())
  container.remove()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

it("the page switch navigates to each page's URL", async () => {
  vi.spyOn(api.agents, "graph").mockResolvedValue(graph)
  const navigate = vi.fn()
  await render(<AgentsPage onToast={vi.fn()} view="network" navigate={navigate} />)
  await act(async () => q("agents-page-tasks")?.click())
  await act(async () => q("agents-page-board")?.click())
  expect(navigate.mock.calls).toEqual([["/agents/tasks"], ["/agents"]])
})

it("the network shows runs and links, and selecting a run opens its tasks", async () => {
  vi.spyOn(api.agents, "graph").mockResolvedValue(graph)
  const navigate = vi.fn()
  await render(<AgentsPage onToast={vi.fn()} view="network" navigate={navigate} />)
  expect(container.querySelectorAll('[data-testid="agents-network-node"]')).toHaveLength(2)
  expect(container.querySelectorAll('[data-testid="agents-network-edge"]')).toHaveLength(1)
  await act(async () => container.querySelector<HTMLElement>('[data-run="claude:a"]')?.click())
  expect(navigate).toHaveBeenCalledWith("/agents/tasks/claude%3Aa")
})

it("the network shows loading, empty and error states", async () => {
  let resolve: (g: AgentGraphResponse) => void = () => {}
  const spy = vi.spyOn(api.agents, "graph").mockImplementation(() => new Promise((r) => { resolve = r }))
  await render(<AgentsPage onToast={vi.fn()} view="network" />)
  expect(q("agents-network-loading")).not.toBeNull()
  await act(async () => resolve({ ...graph, edges: [] }))
  expect(q("agents-network-empty")?.textContent).toContain("last 7 days")
  spy.mockRejectedValue(new Error("500: boom"))
  await act(async () => root.unmount())
  root = createRoot(container)
  await render(<AgentsPage onToast={vi.fn()} view="network" />)
  expect(q("agents-network-error")?.textContent).toContain("boom")
})

it("the network polls and keeps the last result when a poll fails", async () => {
  vi.useFakeTimers()
  const spy = vi.spyOn(api.agents, "graph").mockResolvedValue(graph)
  await render(<AgentsPage onToast={vi.fn()} view="network" />)
  spy.mockRejectedValue(new Error("down"))
  await act(async () => { await vi.advanceTimersByTimeAsync(AGENTS_POLL_MS) })
  expect(spy).toHaveBeenCalledTimes(2)
  expect(container.querySelectorAll('[data-testid="agents-network-node"]')).toHaveLength(2)
  expect(container.textContent).toContain("showing last result")
})

it("the tasks page shows layers, statuses and captures, and opens the viewer on a GIF", async () => {
  const spy = vi.spyOn(api.agents, "tasks").mockResolvedValue(tasks)
  await render(<AgentsPage onToast={vi.fn()} view="tasks" runId="claude:a" />)
  expect(spy).toHaveBeenCalledWith("claude:a")
  expect(container.querySelectorAll('[data-testid="agents-task-node"]')).toHaveLength(2)
  expect(q("task-node-status")?.textContent).toBe("done")
  expect(q("task-node-camera")).not.toBeNull()
  const thumb = container.querySelector<HTMLImageElement>('[data-testid="task-node-strip"] img')
  expect(thumb?.getAttribute("src")).toBe("/api/agents/claude%3Aa/captures/p.1")
  await act(async () => thumb?.closest("button")?.click())
  expect(q("capture-viewer-image")?.getAttribute("src")).toBe("/api/agents/claude%3Aa/captures/p.1")
  await act(async () => q("capture-viewer-close")?.click())
  expect(q("capture-viewer")).toBeNull()
})

it("the tasks page asks for a run when the URL names none, and shows an error", async () => {
  const spy = vi.spyOn(api.agents, "tasks").mockRejectedValue(new Error("404: unknown run"))
  await render(<AgentsPage onToast={vi.fn()} view="tasks" runId={null} />)
  expect(q("agents-tasks-pick")).not.toBeNull()
  expect(spy).not.toHaveBeenCalled()
  await render(<AgentsPage onToast={vi.fn()} view="tasks" runId="claude:zzz" />)
  expect(q("agents-tasks-error")?.textContent).toContain("unknown run")
})
