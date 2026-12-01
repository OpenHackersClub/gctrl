// @vitest-environment happy-dom
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { afterEach, beforeEach, expect, it, vi } from "vitest"
import { api } from "../api/client"
import { LAST_START_KEY } from "../lib/agent-start"
import type { AgentStartOptions } from "../types"
import { NewAgentPage } from "./NewAgentPage"

const options: AgentStartOptions = {
  projects: [
    { key: "gctrl", dir: "/Users/me/workspaces/ohc/gctrl", updated_at: new Date().toISOString(), runs: 4, live: 1 },
    { key: "api", dir: "/Users/me/workspaces/acme/api", updated_at: new Date().toISOString(), runs: 2, live: 0 },
  ],
  harnesses: ["claude-code", "codex"],
}

let container: HTMLDivElement
let root: Root
let onToast: ReturnType<typeof vi.fn>
const byTestId = <T extends HTMLElement>(id: string) => container.querySelector<T>(`[data-testid="${id}"]`)

async function render() {
  await act(async () => root.render(<NewAgentPage onToast={onToast} />))
}

/** Set a controlled field's value the way React's change tracking sees it. */
async function type(el: HTMLInputElement | HTMLTextAreaElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto, "value")?.set?.call(el, value)
    el.dispatchEvent(new Event("input", { bubbles: true }))
  })
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true)
  window.localStorage.clear()
  container = document.createElement("div")
  document.body.append(container)
  root = createRoot(container)
  onToast = vi.fn()
  vi.spyOn(api.agents, "projects").mockResolvedValue(options)
})

afterEach(async () => {
  await act(async () => root.unmount())
  container.remove()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

it("starts the chosen harness in the chosen project with the typed prompt", async () => {
  const start = vi.spyOn(api.agents, "start").mockResolvedValue({ action: "launched", detail: "iTerm2" })
  await render()
  expect(byTestId("new-agent-project-gctrl")?.getAttribute("aria-selected")).toBe("true")

  await act(async () => byTestId("new-agent-project-api")?.click())
  await act(async () => byTestId("new-agent-harness-codex")?.click())
  const prompt = byTestId<HTMLTextAreaElement>("new-agent-prompt")
  if (!prompt) throw new Error("no prompt field")
  await type(prompt, "fix the flaky test")
  expect(byTestId("new-agent-where")?.textContent).toContain("~/workspaces/acme/api")
  await act(async () => byTestId<HTMLButtonElement>("new-agent-start")?.click())

  expect(start).toHaveBeenCalledWith({ project: "api", harness: "codex", prompt: "fix the flaky test" })
  expect(onToast).toHaveBeenCalledWith("Started Codex in api — new iTerm2 window", "success")
  expect(prompt.value).toBe("")
  expect(JSON.parse(window.localStorage.getItem(LAST_START_KEY) ?? "{}")).toEqual({
    project: "api",
    harness: "codex",
  })
})

it("restores the last project and harness, and keeps the prompt when the start fails", async () => {
  window.localStorage.setItem(LAST_START_KEY, JSON.stringify({ project: "api", harness: "codex" }))
  vi.spyOn(api.agents, "start").mockRejectedValue(new Error("403: Automation denied"))
  await render()
  expect(byTestId("new-agent-project-api")?.getAttribute("aria-selected")).toBe("true")
  expect(byTestId("new-agent-harness-codex")?.getAttribute("aria-checked")).toBe("true")

  const prompt = byTestId<HTMLTextAreaElement>("new-agent-prompt")
  if (!prompt) throw new Error("no prompt field")
  await type(prompt, "ship it")
  await act(async () => byTestId<HTMLButtonElement>("new-agent-start")?.click())
  expect(onToast).toHaveBeenCalledWith(expect.stringMatching(/Automation denied/), "error")
  expect(prompt.value).toBe("ship it")
})

it("filters projects by key or directory", async () => {
  await render()
  const filter = byTestId<HTMLInputElement>("new-agent-filter")
  if (!filter) throw new Error("no filter field")
  await type(filter, "acme")
  expect(byTestId("new-agent-project-api")).not.toBeNull()
  expect(byTestId("new-agent-project-gctrl")).toBeNull()
})
