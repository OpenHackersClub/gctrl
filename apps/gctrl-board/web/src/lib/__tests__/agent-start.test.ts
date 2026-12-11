import { describe, expect, it } from "vitest"
import { HARNESS_MARK } from "../../components/AgentRunCard"
import {
  HARNESS_LABEL,
  filterProjects,
  shortenHome,
  startErrorMessage,
  startResultMessage,
} from "../agent-start"
import type { AgentStartProject } from "../../types"

const project = (key: string, dir: string): AgentStartProject => ({
  key,
  dir,
  updated_at: "2026-12-01T00:00:00Z",
  runs: 1,
  live: 0,
})

describe("filterProjects", () => {
  const projects = [
    project("gctrl", "/Users/me/workspaces/ohc/gctrl"),
    project("api", "/Users/me/workspaces/acme/api"),
  ]

  it("keeps every project for an empty query", () => {
    expect(filterProjects(projects, "  ")).toEqual(projects)
  })

  it("matches every word against the key or directory, ignoring case", () => {
    expect(filterProjects(projects, "ACME").map((p) => p.key)).toEqual(["api"])
    expect(filterProjects(projects, "ohc ctrl").map((p) => p.key)).toEqual(["gctrl"])
    expect(filterProjects(projects, "acme gctrl")).toEqual([])
  })
})

describe("shortenHome", () => {
  it("replaces the home directory with ~", () => {
    expect(shortenHome("/Users/me/workspaces/api")).toBe("~/workspaces/api")
    expect(shortenHome("/home/me")).toBe("~")
    expect(shortenHome("/opt/src/api")).toBe("/opt/src/api")
  })
})

describe("start toasts", () => {
  it("names the harness and project on success", () => {
    expect(startResultMessage({ action: "launched", detail: "iTerm2" }, "codex", "api")).toEqual({
      message: "Started Codex in api — new iTerm2 window",
      type: "success",
    })
  })

  it("explains the kernel's refusals", () => {
    expect(startErrorMessage(new Error("403: denied"))).toMatch(/Automation denied/)
    expect(startErrorMessage(new Error("404: unknown project"))).toMatch(/no checkout/)
    expect(startErrorMessage(new Error("413: prompt is over 64 KiB"))).toMatch(/64 KiB/)
    expect(startErrorMessage(new Error("502: osascript"))).toBe("Start failed: 502: osascript")
  })
})

describe("harness marks", () => {
  it("names every harness the kernel lists, Antigravity included", () => {
    expect(HARNESS_LABEL.antigravity).toBe("Antigravity")
    expect(HARNESS_MARK.antigravity.label).toBe("AG")
    expect(Object.keys(HARNESS_MARK).sort()).toEqual(Object.keys(HARNESS_LABEL).sort())
  })
})
