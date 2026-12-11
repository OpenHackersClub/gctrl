import type { AgentHarness, AgentOpenResult, AgentStartProject } from "../types"

export const HARNESS_LABEL: Record<AgentHarness, string> = {
  "claude-code": "Claude Code",
  codex: "Codex",
  hermes: "Hermes Agent",
  pi: "Pi",
  antigravity: "Antigravity",
}

/** The last project and harness a run started with, restored on the next visit. */
export const LAST_START_KEY = "gctrl.agents.lastStart"

export interface LastStart {
  project: string | null
  harness: AgentHarness | null
}

export function loadLastStart(): LastStart {
  try {
    const raw = window.localStorage.getItem(LAST_START_KEY)
    const parsed: unknown = raw ? JSON.parse(raw) : null
    if (parsed && typeof parsed === "object") {
      const { project, harness } = parsed as Record<string, unknown>
      return {
        project: typeof project === "string" ? project : null,
        harness: typeof harness === "string" && harness in HARNESS_LABEL ? (harness as AgentHarness) : null,
      }
    }
  } catch {
    // Storage unavailable or corrupt: start from the defaults.
  }
  return { project: null, harness: null }
}

export function saveLastStart(last: LastStart): void {
  try {
    window.localStorage.setItem(LAST_START_KEY, JSON.stringify(last))
  } catch {
    // Storage unavailable (private mode): the choice lasts for this visit.
  }
}

/** Projects whose key or directory contains every word of `query`, case-insensitively. */
export function filterProjects(projects: AgentStartProject[], query: string): AgentStartProject[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean)
  if (words.length === 0) return projects
  return projects.filter((p) => {
    const hay = `${p.key} ${p.dir}`.toLowerCase()
    return words.every((w) => hay.includes(w))
  })
}

/** `/Users/<name>/rest` → `~/rest`, for display only. */
export function shortenHome(dir: string): string {
  return dir.replace(/^\/(Users|home)\/[^/]+(?=\/|$)/, "~")
}

export interface StartToast {
  message: string
  type: "success" | "error"
}

export function startResultMessage(
  result: AgentOpenResult,
  harness: AgentHarness,
  project: string,
): StartToast {
  if (result.action === "launched") {
    return { message: `Started ${HARNESS_LABEL[harness]} in ${project} — new iTerm2 window`, type: "success" }
  }
  return { message: `Not started: ${result.detail ?? result.action}`, type: "error" }
}

/** Toast copy for a failed start call (`request` throws `"<status>: <body>"`). */
export function startErrorMessage(error: unknown): string {
  const text = error instanceof Error ? error.message : String(error)
  if (text.startsWith("403")) return "Automation denied — allow gctrl to control iTerm2 in System Settings"
  if (text.startsWith("404")) return "That project has no checkout any more — reload the list"
  if (text.startsWith("413")) return "The prompt is over 64 KiB"
  return `Start failed: ${text}`
}
