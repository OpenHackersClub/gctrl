import { describe, expect, it } from "vitest"

import { parseRoute } from "./useRoute"

// Each test asserts the exact discriminated-union shape `parseRoute`
// returns. The Schedule routes are new in M1b — adding a fourth
// top-level page to a closed union; the existing pages MUST keep
// parsing the same.

describe("parseRoute — schedule routes (M1b)", () => {
  it("/schedule → schedule page with no name + no runId", () => {
    expect(parseRoute("/schedule")).toEqual({
      page: "schedule",
      name: null,
      runId: null,
    })
    expect(parseRoute("/schedule/")).toEqual({
      page: "schedule",
      name: null,
      runId: null,
    })
  })

  it("/schedule/:name → schedule page with the routine name", () => {
    expect(parseRoute("/schedule/audit.codebase")).toEqual({
      page: "schedule",
      name: "audit.codebase",
      runId: null,
    })
  })

  it("/schedule/:name/runs/:run_id → schedule with name + runId", () => {
    expect(parseRoute("/schedule/audit.codebase/runs/abc-123")).toEqual({
      page: "schedule",
      name: "audit.codebase",
      runId: "abc-123",
    })
  })

  it("regression: /schedule/:name does NOT shadow /analytics/sessions/:id", () => {
    // `parseRoute` matches in priority order; the analytics-sessions
    // pattern is more specific and must still win for analytics paths.
    expect(parseRoute("/analytics/sessions/sess-1")).toEqual({
      page: "analytics",
      tab: "sessions",
      sessionId: "sess-1",
    })
  })

  it("sends deprecated inbox links to the agents board", () => {
    expect(parseRoute("/inbox")).toEqual({ page: "agents", view: "board", runId: null })
    expect(parseRoute("/inbox/")).toEqual({ page: "agents", view: "board", runId: null })
    expect(parseRoute("/inbox/thread-123")).toEqual({ page: "agents", view: "board", runId: null })
    expect(parseRoute("/inboxes")).toEqual({
      page: "board",
      projectKey: null,
      view: "kanban",
    })
  })

  it("regression: existing routes still parse after the schedule branch", () => {
    expect(parseRoute("/")).toEqual({
      page: "board",
      projectKey: null,
      view: "kanban",
    })
    expect(parseRoute("/analytics")).toEqual({
      page: "analytics",
      tab: "overview",
      sessionId: null,
    })
    expect(parseRoute("/settings/macos-spaces")).toEqual({
      page: "settings",
      section: "macos-spaces",
    })
  })

  it("an unknown path falls back to the board (no false schedule match)", () => {
    expect(parseRoute("/garbage")).toEqual({
      page: "board",
      projectKey: null,
      view: "kanban",
    })
    // Specifically — `/scheduler` (singular ≠ plural) MUST NOT be
    // mistaken for /schedule.
    expect(parseRoute("/scheduler")).toEqual({
      page: "board",
      projectKey: null,
      view: "kanban",
    })
  })
})

describe("parseRoute — agents route", () => {
  it("/agents → agents page", () => {
    expect(parseRoute("/agents")).toEqual({ page: "agents", view: "board", runId: null })
    expect(parseRoute("/agents/")).toEqual({ page: "agents", view: "board", runId: null })
  })

  it("/agentsx stays on the board", () => {
    expect(parseRoute("/agentsx")).toEqual({ page: "board", projectKey: null, view: "kanban" })
  })
})

describe("parseRoute — new agent", () => {
  it("/agents/new → the new-agent page; /agents stays the board", () => {
    expect(parseRoute("/agents/new")).toEqual({ page: "new-agent" })
    expect(parseRoute("/agents/new/")).toEqual({ page: "new-agent" })
    expect(parseRoute("/agents")).toEqual({ page: "agents", view: "board", runId: null })
  })
})

describe("parseRoute — agents graph pages", () => {
  it("/agents/network → the network page", () => {
    expect(parseRoute("/agents/network")).toEqual({ page: "agents", view: "network", runId: null })
    expect(parseRoute("/agents/network/")).toEqual({ page: "agents", view: "network", runId: null })
  })

  it("/agents/tasks(/:runId) → the tasks page with the decoded run id", () => {
    expect(parseRoute("/agents/tasks")).toEqual({ page: "agents", view: "tasks", runId: null })
    expect(parseRoute("/agents/tasks/claude%3Aabc")).toEqual({
      page: "agents",
      view: "tasks",
      runId: "claude:abc",
    })
    expect(parseRoute("/agents/tasks/%E0%A4%A")).toEqual({ page: "agents", view: "tasks", runId: null })
  })
})
