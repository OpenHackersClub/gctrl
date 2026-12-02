/**
 * Worker → kernel forwarding: only allowlisted routes reach the kernel, the
 * upstream request carries the kernel bearer token and nothing from the
 * client's headers, and responses carry no wildcard CORS header.
 */
import { env } from "cloudflare:test"
import { afterEach, beforeEach, describe, expect, it, type MockInstance, vi } from "vitest"
import { KERNEL_ROUTES, matchKernelRoute } from "../../src/kernel"
import { type Env, makeWorker } from "../../src/worker"
import { makeAccessVerifier } from "../../src/access"

const KERNEL = "https://kernel.example"
const TOKEN = "k".repeat(64)
const ORIGIN = "https://board.example"

const worker = makeWorker({ access: makeAccessVerifier() })
const kernelEnv = (overrides: Partial<Env> = {}): Env => ({
  ...(env as unknown as Env),
  ALLOW_ANONYMOUS: "true",
  KERNEL_URL: KERNEL,
  KERNEL_API_TOKEN: TOKEN,
  ...overrides,
})

interface Upstream {
  readonly url: string
  readonly method: string
  readonly headers: Headers
  readonly body: string | null
}

let fetchSpy: MockInstance<typeof fetch>
let upstream: Upstream[]

beforeEach(() => {
  upstream = []
  fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const r = new Request(input as RequestInfo, init)
    upstream.push({
      url: r.url,
      method: r.method,
      headers: r.headers,
      body: r.method === "GET" ? null : await r.text(),
    })
    return new Response(JSON.stringify({ ok: true }), {
      status: 200,
      headers: {
        "Content-Type": "application/json",
        "Access-Control-Allow-Origin": "*",
        "Set-Cookie": "kernel=1",
      },
    })
  })
})

afterEach(() => {
  fetchSpy.mockRestore()
})

const call = (path: string, init: RequestInit = {}, e: Env = kernelEnv()) =>
  worker.fetch(new Request(`${ORIGIN}${path}`, init), e)

describe("kernel allowlist", () => {
  it("forwards an allowlisted read with a fresh header set and the bearer token", async () => {
    const res = await call("/api/net/stats?since=1h", {
      headers: {
        Accept: "application/json",
        Cookie: "CF_Authorization=browser-jwt; session=abc",
        "Cf-Access-Jwt-Assertion": "browser-jwt",
        "Cf-Access-Authenticated-User-Email": "operator@example.com",
        Authorization: "Bearer client-supplied",
        "X-Forwarded-For": "203.0.113.7",
        "X-Custom": "1",
      },
    })
    expect(res.status).toBe(200)
    expect(upstream).toHaveLength(1)
    const [u] = upstream
    expect(u.url).toBe(`${KERNEL}/api/net/stats?since=1h`)
    expect(u.method).toBe("GET")
    expect(u.headers.get("Authorization")).toBe(`Bearer ${TOKEN}`)
    expect(u.headers.get("Accept")).toBe("application/json")
    const names = [...u.headers.keys()].sort()
    expect(names).toEqual(["accept", "authorization"])
  })

  it("strips wildcard CORS and cookies from the kernel response", async () => {
    const res = await call("/api/analytics/latency")
    expect(res.status).toBe(200)
    expect(res.headers.get("Access-Control-Allow-Origin")).toBeNull()
    expect(res.headers.get("Set-Cookie")).toBeNull()
    expect(res.headers.get("Content-Type")).toBe("application/json")
    expect(await res.json()).toEqual({ ok: true })
  })

  it.each([
    ["GET", "/api/agents"],
    ["GET", "/api/agents/projects"],
    ["POST", "/api/agents"],
    ["POST", "/api/agents/run-1/approve"],
    ["POST", "/api/schedules"],
    ["POST", "/api/schedules/nightly/run"],
    ["POST", "/api/schedules/nightly/enable"],
    ["PATCH", "/api/schedules/nightly"],
    ["DELETE", "/api/schedules/runs"],
    ["GET", "/api/macos/health"],
    ["POST", "/api/macos/spaces/1/switch"],
    ["POST", "/api/github/exec"],
    ["POST", "/api/wrangler/exec"],
    ["GET", "/api/inbox/messages"],
    ["GET", "/api/prompts"],
    ["GET", "/api/memory"],
    ["POST", "/api/vault/mounts"],
    ["GET", "/api/browser/sessions"],
    ["POST", "/api/net/stats"],
    ["POST", "/api/sessions"],
    ["GET", "/api/sessions/abc/spans"],
  ])("does not forward %s %s", async (method, path) => {
    const res = await call(path, {
      method,
      headers: { "Content-Type": "application/json" },
      body: method === "GET" ? undefined : "{}",
    })
    expect(upstream).toHaveLength(0)
    expect(res.headers.get("Access-Control-Allow-Origin")).toBeNull()
  })

  it("returns 404 for a route outside the allowlist", async () => {
    const res = await call("/api/agents")
    expect(res.status).toBe(404)
  })

  it("forwards the SSE session stream instead of the D1 session lookup", async () => {
    await call("/api/sessions/stream", { headers: { Accept: "text/event-stream", "Last-Event-ID": "42" } })
    expect(upstream).toHaveLength(1)
    expect(upstream[0].url).toBe(`${KERNEL}/api/sessions/stream`)
    expect(upstream[0].headers.get("Accept")).toBe("text/event-stream")
    expect(upstream[0].headers.get("Last-Event-ID")).toBe("42")
  })

  it("forwards narrowed analytics rollups and keeps the unnarrowed ones on D1", async () => {
    await call("/api/analytics/cost?kind=internal")
    expect(upstream.map((u) => u.url)).toEqual([`${KERNEL}/api/analytics/cost?kind=internal`])
    const res = await call("/api/analytics/cost")
    expect(res.status).toBe(200)
    expect(upstream).toHaveLength(1)
  })

  it("forwards a JSON POST to a compute-only team route with its body", async () => {
    const res = await call("/api/team/recommend", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: "session=abc" },
      body: JSON.stringify({ labels: ["bug"] }),
    })
    expect(res.status).toBe(200)
    expect(upstream).toHaveLength(1)
    const [u] = upstream
    expect(u.method).toBe("POST")
    expect(u.body).toBe('{"labels":["bug"]}')
    expect(u.headers.get("Content-Type")).toBe("application/json")
    expect(u.headers.get("Cookie")).toBeNull()
    expect(u.headers.get("Authorization")).toBe(`Bearer ${TOKEN}`)
  })

  it("refuses a non-JSON POST to a team route", async () => {
    const res = await call("/api/team/render", {
      method: "POST",
      headers: { "Content-Type": "text/plain" },
      body: "{}",
    })
    expect(res.status).toBe(415)
    expect(upstream).toHaveLength(0)
  })

  it("refuses an oversized POST body", async () => {
    const res = await call("/api/team/render", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ persona_ids: ["x".repeat(70 * 1024)] }),
    })
    expect(res.status).toBe(413)
    expect(upstream).toHaveLength(0)
  })

  it("refuses a cross-site state-changing request", async () => {
    const res = await call("/api/team/recommend", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: "https://attacker.example" },
      body: "{}",
    })
    expect(res.status).toBe(403)
    expect(upstream).toHaveLength(0)
    const viaFetchMeta = await call("/api/board/projects", {
      method: "POST",
      headers: { "Content-Type": "application/json", "Sec-Fetch-Site": "cross-site" },
      body: JSON.stringify({ name: "X", key: "X" }),
    })
    expect(viaFetchMeta.status).toBe(403)
  })

  it("accepts a same-origin state-changing request", async () => {
    const res = await call("/api/team/recommend", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: ORIGIN, "Sec-Fetch-Site": "same-origin" },
      body: "{}",
    })
    expect(res.status).toBe(200)
  })

  it("does not call the kernel when KERNEL_API_TOKEN is unset", async () => {
    const e = kernelEnv({ KERNEL_API_TOKEN: undefined })
    const net = await call("/api/net/stats", {}, e)
    expect(net.status).toBe(404)
    const acc = await call("/api/board/issues/BOARD-1/acceptance", {}, e)
    expect(await acc.json()).toMatchObject({ total: 0 })
    const stats = await call("/api/inbox/stats", {}, e)
    expect(await stats.json()).toMatchObject({ total: 0 })
    expect(upstream).toHaveLength(0)
  })

  it("sends the bearer token on the acceptance and inbox-stats reads", async () => {
    await call("/api/board/issues/BOARD-1/acceptance", { headers: { Cookie: "a=b" } })
    await call("/api/inbox/stats", { headers: { Cookie: "a=b" } })
    expect(upstream.map((u) => u.url)).toEqual([
      `${KERNEL}/api/board/issues/BOARD-1/acceptance`,
      `${KERNEL}/api/inbox/stats`,
    ])
    for (const u of upstream) {
      expect(u.headers.get("Authorization")).toBe(`Bearer ${TOKEN}`)
      expect(u.headers.get("Cookie")).toBeNull()
    }
  })

  it("sends the bearer token on every analytics sync request", async () => {
    const res = await call("/api/analytics/sync", { method: "POST", headers: { "Content-Type": "application/json" } })
    expect(res.status).toBe(200)
    expect(upstream.length).toBeGreaterThanOrEqual(6)
    for (const u of upstream) {
      expect(u.url.startsWith(`${KERNEL}/api/`)).toBe(true)
      expect(u.headers.get("Authorization")).toBe(`Bearer ${TOKEN}`)
    }
  })

  it("lists only GET routes plus the two compute-only team POSTs", () => {
    const posts = KERNEL_ROUTES.filter((r) => r.method !== "GET")
    expect(posts).toHaveLength(2)
    expect(posts[0].pattern.test("/api/team/recommend")).toBe(true)
    expect(posts[1].pattern.test("/api/team/render")).toBe(true)
    expect(matchKernelRoute("GET", new URL(`${ORIGIN}/api/schedules/a/b/runs`))).toBeNull()
  })
})
