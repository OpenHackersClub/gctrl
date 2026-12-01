import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

import { api } from "./client"

type DesktopShim = { apiBase?: string }

const setDesktop = (value: DesktopShim | undefined) => {
  ;(globalThis as unknown as { desktop?: DesktopShim }).desktop = value
}

describe("api client base URL resolution", () => {
  let fetchMock: ReturnType<typeof vi.fn>

  beforeEach(() => {
    fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify([]), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
  })

  afterEach(() => {
    setDesktop(undefined)
  })

  it("issues a relative request when no desktop bridge is present (web context)", async () => {
    setDesktop(undefined)
    await api.projects.list()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/board/projects")
  })

  it("prepends desktop.apiBase when the Electron preload exposes one", async () => {
    setDesktop({ apiBase: "http://127.0.0.1:4318" })
    await api.projects.list()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("http://127.0.0.1:4318/api/board/projects")
  })

  it("never produces a file:// URL for inbox endpoints", async () => {
    setDesktop({ apiBase: "http://127.0.0.1:4318" })
    await api.inbox.stats()
    const [url] = fetchMock.mock.calls[0]
    expect(String(url)).not.toMatch(/^file:/)
    expect(String(url)).toMatch(/^http:\/\/127\.0\.0\.1:4318\//)
  })

  it("strips a trailing slash on apiBase to avoid a double slash", async () => {
    setDesktop({ apiBase: "http://127.0.0.1:4318/" })
    await api.projects.list()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("http://127.0.0.1:4318/api/board/projects")
  })

  // macOS driver routes live at the kernel root (`/api/macos/*`), not
  // under `/api/board`. Regression guard: the renderer must hit the
  // driver-macos LKM directly.
  it("macos.health hits /api/macos/health (not /api/board/...)", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(
          JSON.stringify({
            os: "macos",
            version: "15.2",
            capabilities: [],
            permissions: { accessibility: "not_requested" },
            version_skew: false,
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop({ apiBase: "http://127.0.0.1:4318" })
    await api.macos.health()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("http://127.0.0.1:4318/api/macos/health")
  })

  it("macos.name posts to /api/macos/spaces/:id/name with JSON body", async () => {
    fetchMock = vi.fn(async () => new Response(null, { status: 204 }))
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.macos.name(3, "inbox")
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/macos/spaces/3/name")
    expect(init?.method).toBe("POST")
    expect(JSON.parse(init?.body as string)).toEqual({ name: "inbox" })
  })

  it("macos.unname DELETEs /api/macos/spaces/:id/name", async () => {
    fetchMock = vi.fn(async () => new Response(null, { status: 204 }))
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.macos.unname(7)
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/macos/spaces/7/name")
    expect(init?.method).toBe("DELETE")
  })

  it("macos.promptAccessibility POSTs /api/macos/permissions/accessibility/prompt", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ accessibility: "denied" }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    const res = await api.macos.promptAccessibility()
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/macos/permissions/accessibility/prompt")
    expect(init?.method).toBe("POST")
    expect(res.accessibility).toBe("denied")
  })

  // ── Schedules (M1a kernel substrate) ──

  it("schedules.list hits /api/schedules at the kernel root", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(JSON.stringify({ schedules: [] }), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.schedules.list()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/schedules")
  })

  it("schedules.summary hits /api/schedules/summary", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(
          JSON.stringify({
            total: 0,
            by_health: { green: 0, amber: 0, red: 0, pending: 0, paused: 0 },
            runs_last_24h: { success: 0, failure: 0 },
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    const summary = await api.schedules.summary()
    const [url] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/schedules/summary")
    expect(summary.total).toBe(0)
  })

  it("schedules.runs encodes the schedule name + applies filters", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(
          JSON.stringify({ schedule_id: "x", schedule_name: "audit.codebase", runs: [] }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.schedules.runs("audit.codebase", {
      since: "2026-05-01T00:00:00Z",
      status: "failure",
      limit: 50,
    })
    const [url] = fetchMock.mock.calls[0]
    expect(String(url)).toBe(
      "/api/schedules/audit.codebase/runs?since=2026-05-01T00%3A00%3A00Z&status=failure&limit=50",
    )
  })

  it("schedules.runNow POSTs to the kernel manual-fire endpoint", async () => {
    fetchMock = vi.fn(
      async () =>
        new Response(
          JSON.stringify({ id: "x", name: "audit.codebase", fired: true, status: 200, error: null }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    )
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.schedules.runNow("audit.codebase")
    const [url, init] = fetchMock.mock.calls[0]
    expect(url).toBe("/api/schedules/audit.codebase/run")
    expect(init?.method).toBe("POST")
  })

  it("schedules.enable / disable POST to toggle endpoints", async () => {
    fetchMock = vi.fn(async () => new Response(null, { status: 204 }))
    globalThis.fetch = fetchMock as unknown as typeof globalThis.fetch
    setDesktop(undefined)
    await api.schedules.enable("audit.codebase")
    expect(fetchMock.mock.calls[0][0]).toBe("/api/schedules/audit.codebase/enable")
    expect(fetchMock.mock.calls[0][1]?.method).toBe("POST")
    await api.schedules.disable("audit.codebase")
    expect(fetchMock.mock.calls[1][0]).toBe("/api/schedules/audit.codebase/disable")
    expect(fetchMock.mock.calls[1][1]?.method).toBe("POST")
  })

  // driver-agents routes live at the kernel root (`/api/agents`).
  it("agents.approve binds approval to the displayed hand-off", async () => {
    const expected = { n: 1, who: "operator", type: "signoff" as const, action: "Merge change" }
    await api.agents.approve("codex:a", expected)
    expect(fetchMock.mock.calls[0][0]).toBe("/api/agents/codex%3Aa/approve")
    expect(JSON.parse(fetchMock.mock.calls[0][1]?.body as string)).toEqual({ n: 1, expected })
  })

  it("agents.list passes both filter flags", async () => {
    setDesktop(undefined)
    await api.agents.list({ includeHeadless: false, includeStale: true })
    expect(fetchMock.mock.calls[0][0]).toBe(
      "/api/agents?include_headless=false&include_stale=true",
    )
  })

  it("agents.open POSTs to the encoded run id, with dry_run only when asked", async () => {
    setDesktop(undefined)
    await api.agents.open("claude:26e3373e-8358-416b-83f3-355a59325193")
    expect(fetchMock.mock.calls[0][0]).toBe(
      "/api/agents/claude%3A26e3373e-8358-416b-83f3-355a59325193/open",
    )
    expect(fetchMock.mock.calls[0][1]?.method).toBe("POST")
    await api.agents.open("codex:abc", { dryRun: true })
    expect(fetchMock.mock.calls[1][0]).toBe("/api/agents/codex%3Aabc/open?dry_run=true")
  })

  it("agents.start POSTs the project, harness and prompt to /api/agents", async () => {
    setDesktop(undefined)
    const body = { project: "api", harness: "claude-code" as const, prompt: "fix the build" }
    await api.agents.start(body)
    expect(fetchMock.mock.calls[0][0]).toBe("/api/agents")
    expect(fetchMock.mock.calls[0][1]?.method).toBe("POST")
    expect(JSON.parse(fetchMock.mock.calls[0][1]?.body as string)).toEqual(body)
    await api.agents.start(body, { dryRun: true })
    expect(fetchMock.mock.calls[1][0]).toBe("/api/agents?dry_run=true")
    await api.agents.projects()
    expect(fetchMock.mock.calls[2][0]).toBe("/api/agents/projects")
  })
})
