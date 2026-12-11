import { useState, useCallback, useEffect } from "react"

export type BoardView = "kanban" | "gantt"

export type AnalyticsTab =
  | "overview"
  | "sessions"
  | "usage"
  | "evals"
  | "contributions"

/** The page switch on `/agents` (agent-panel.md § Board page). */
export type AgentsView = "board" | "network" | "tasks"

export type Route =
  | { page: "board"; projectKey: string | null; view: BoardView }
  | { page: "analytics"; tab: AnalyticsTab; sessionId: string | null }
  | { page: "settings"; section: "macos-spaces" }
  | { page: "schedule"; name: string | null; runId: string | null }
  | { page: "agents"; view: AgentsView; runId: string | null }
  | { page: "new-agent" }

export function parseRoute(pathname: string): Route {
  // /agents/new — start an agent in a project (agent-panel.md § Start a run)
  if (pathname === "/agents/new" || pathname === "/agents/new/") {
    return { page: "new-agent" }
  }

  // /agents — every Claude Code / Codex run (agent-panel.md § Board page)
  if (pathname === "/agents" || pathname === "/agents/") {
    return { page: "agents", view: "board", runId: null }
  }

  // /agents/network and /agents/tasks(/:runId) — the graph pages
  if (pathname === "/agents/network" || pathname === "/agents/network/") {
    return { page: "agents", view: "network", runId: null }
  }
  const agentTasks = pathname.match(/^\/agents\/tasks(?:\/([^/]+))?\/?$/)
  if (agentTasks) {
    let runId: string | null = null
    try {
      runId = agentTasks[1] ? decodeURIComponent(agentTasks[1]) : null
    } catch {
      runId = null
    }
    return { page: "agents", view: "tasks", runId }
  }

  // /analytics/sessions/:sessionId
  const analyticsSession = pathname.match(/^\/analytics\/sessions\/([^/]+)/)
  if (analyticsSession) {
    return { page: "analytics", tab: "sessions", sessionId: analyticsSession[1] }
  }

  // /analytics/:tab
  const analyticsTab = pathname.match(
    /^\/analytics\/(overview|sessions|usage|evals|contributions)\/?$/,
  )
  if (analyticsTab) {
    return { page: "analytics", tab: analyticsTab[1] as AnalyticsTab, sessionId: null }
  }

  // /analytics
  if (pathname === "/analytics" || pathname === "/analytics/") {
    return { page: "analytics", tab: "overview", sessionId: null }
  }

  // /settings/macos-spaces
  if (pathname === "/settings/macos-spaces" || pathname === "/settings/macos-spaces/") {
    return { page: "settings", section: "macos-spaces" }
  }

  // /schedule/:name/runs/:run_id — most-specific first
  const scheduleRun = pathname.match(/^\/schedule\/([^/]+)\/runs\/([^/]+)\/?$/)
  if (scheduleRun) {
    return { page: "schedule", name: scheduleRun[1], runId: scheduleRun[2] }
  }

  // /schedule/:name
  const scheduleName = pathname.match(/^\/schedule\/([^/]+)\/?$/)
  if (scheduleName) {
    return { page: "schedule", name: scheduleName[1], runId: null }
  }

  // /schedule
  if (pathname === "/schedule" || pathname === "/schedule/") {
    return { page: "schedule", name: null, runId: null }
  }

  // /inbox and /inbox/:threadId — the inbox is deprecated (gctrl-inbox.md);
  // its links open the agents board, whose Needs you column lists open requests.
  if (/^\/inbox(\/|$)/.test(pathname)) {
    return { page: "agents", view: "board", runId: null }
  }

  // /projects/:key(/gantt)?
  const projectMatch = pathname.match(/^\/projects\/([^/]+?)(?:\/(gantt))?\/?$/)
  if (projectMatch) {
    return {
      page: "board",
      projectKey: projectMatch[1],
      view: projectMatch[2] === "gantt" ? "gantt" : "kanban",
    }
  }

  // / or anything else — board with no project selected
  return { page: "board", projectKey: null, view: "kanban" }
}

export function useRoute(): { route: Route; navigate: (path: string) => void } {
  const [route, setRoute] = useState<Route>(() => parseRoute(window.location.pathname))

  const navigate = useCallback((path: string) => {
    window.history.pushState(null, "", path)
    setRoute(parseRoute(path))
  }, [])

  useEffect(() => {
    const onPopState = () => {
      setRoute(parseRoute(window.location.pathname))
    }
    window.addEventListener("popstate", onPopState)
    return () => window.removeEventListener("popstate", onPopState)
  }, [])

  return { route, navigate }
}
