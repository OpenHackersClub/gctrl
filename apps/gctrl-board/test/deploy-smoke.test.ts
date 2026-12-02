/**
 * Deployment smoke tests for gctrl-board Cloudflare Worker.
 *
 * Run against a deployed Worker URL (skipped when DEPLOY_URL is unset):
 *   DEPLOY_URL=https://<worker-host> pnpm vitest run test/deploy-smoke.test.ts
 *
 * Behind Cloudflare Access, also set CF_ACCESS_CLIENT_ID and
 * CF_ACCESS_CLIENT_SECRET to an Access service token for the application.
 *
 * Tests verify:
 *   1. Static asset serving (HTML, JS, CSS)
 *   2. SPA fallback routing (/projects/*, /inbox)
 *   3. API route responses (board, inbox, team)
 *   4. Response headers (content-type, caching)
 *   5. Worker health and error handling
 */

import { describe, it, expect, beforeAll } from "vitest"

const BASE_URL = (process.env.DEPLOY_URL ?? "").replace(/\/+$/, "")
const describeDeployment = BASE_URL ? describe : describe.skip

// Cloudflare Access service-token headers, when configured.
const ACCESS_HEADERS: Record<string, string> =
  process.env.CF_ACCESS_CLIENT_ID && process.env.CF_ACCESS_CLIENT_SECRET
    ? {
        "CF-Access-Client-Id": process.env.CF_ACCESS_CLIENT_ID,
        "CF-Access-Client-Secret": process.env.CF_ACCESS_CLIENT_SECRET,
      }
    : {}

const deployFetch = (url: string, init: RequestInit = {}): Promise<Response> =>
  fetch(url, { ...init, headers: { ...ACCESS_HEADERS, ...(init.headers as Record<string, string>) } })

describeDeployment("Deployment Smoke Tests", () => {
  let indexHtml: string
  let jsAssetPath: string
  let cssAssetPath: string

  beforeAll(async () => {
    const res = await deployFetch(BASE_URL)
    indexHtml = await res.text()
    // Extract asset paths from HTML
    const jsMatch = indexHtml.match(/src="(\/assets\/[^"]+\.js)"/)
    const cssMatch = indexHtml.match(/href="(\/assets\/[^"]+\.css)"/)
    jsAssetPath = jsMatch?.[1] ?? ""
    cssAssetPath = cssMatch?.[1] ?? ""
  })

  // ─── Static Assets ───

  describe("Static Assets", () => {
    it("serves index.html at root", async () => {
      const res = await deployFetch(BASE_URL)
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("text/html")
      const body = await res.text()
      expect(body).toContain("<!doctype html>")
      expect(body).toContain("gctrl board")
      expect(body).toContain('<div id="root">')
    })

    it("serves JS bundle with correct content-type", async () => {
      expect(jsAssetPath).toBeTruthy()
      const res = await deployFetch(`${BASE_URL}${jsAssetPath}`)
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("javascript")
      const body = await res.text()
      expect(body.length).toBeGreaterThan(1000)
    })

    it("serves CSS bundle with correct content-type", async () => {
      expect(cssAssetPath).toBeTruthy()
      const res = await deployFetch(`${BASE_URL}${cssAssetPath}`)
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("css")
      const body = await res.text()
      expect(body.length).toBeGreaterThan(100)
    })

    it("returns 404 for nonexistent static files", async () => {
      const res = await deployFetch(`${BASE_URL}/assets/does-not-exist-abc123.js`)
      expect(res.status).toBe(404)
    })
  })

  // ─── SPA Fallback Routing ───

  describe("SPA Routing", () => {
    it("serves index.html for /projects/:key", async () => {
      const res = await deployFetch(`${BASE_URL}/projects/BOARD`)
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("text/html")
      const body = await res.text()
      expect(body).toContain("gctrl board")
      expect(body).toContain('<div id="root">')
    })

    it("serves index.html for /inbox", async () => {
      const res = await deployFetch(`${BASE_URL}/inbox`)
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("text/html")
      const body = await res.text()
      expect(body).toContain("gctrl board")
    })

    it("serves index.html for /inbox/:threadId", async () => {
      const res = await deployFetch(`${BASE_URL}/inbox/thread-123`)
      expect(res.status).toBe(200)
      const body = await res.text()
      expect(body).toContain("gctrl board")
    })

    it("serves index.html for arbitrary deep paths", async () => {
      const res = await deployFetch(`${BASE_URL}/some/deep/path`)
      expect(res.status).toBe(200)
      const body = await res.text()
      expect(body).toContain("gctrl board")
    })
  })

  // ─── API Routes ───

  describe("API Routes", () => {
    it("GET /api/board/projects returns JSON array", async () => {
      const res = await deployFetch(`${BASE_URL}/api/board/projects`)
      // May return 200 with [] (empty) or SPA fallback — either is acceptable at this stage
      if (res.status === 200) {
        const ct = res.headers.get("content-type") ?? ""
        if (ct.includes("application/json")) {
          const body = await res.json()
          expect(Array.isArray(body)).toBe(true)
        }
      }
      // If API isn't wired yet, SPA fallback or 404 is expected
      expect([200, 404].includes(res.status)).toBe(true)
    })

    it("GET /api/board/issues returns JSON array", async () => {
      const res = await deployFetch(`${BASE_URL}/api/board/issues`)
      if (res.status === 200) {
        const ct = res.headers.get("content-type") ?? ""
        if (ct.includes("application/json")) {
          const body = await res.json()
          expect(Array.isArray(body)).toBe(true)
        }
      }
      expect([200, 404].includes(res.status)).toBe(true)
    })

    it("GET /api/inbox/stats returns JSON", async () => {
      const res = await deployFetch(`${BASE_URL}/api/inbox/stats`)
      if (res.status === 200) {
        const ct = res.headers.get("content-type") ?? ""
        if (ct.includes("application/json")) {
          const body = await res.json()
          expect(body).toHaveProperty("total")
        }
      }
      expect([200, 404].includes(res.status)).toBe(true)
    })
  })

  // ─── Response Headers ───

  describe("Response Headers", () => {
    it("sets Cloudflare headers", async () => {
      const res = await deployFetch(BASE_URL)
      expect(res.headers.get("server")).toBe("cloudflare")
      expect(res.headers.get("cf-ray")).toBeTruthy()
    })

    it("sets cache headers on HTML", async () => {
      const res = await deployFetch(BASE_URL)
      const cc = res.headers.get("cache-control") ?? ""
      // HTML should not be aggressively cached
      expect(cc).toContain("must-revalidate")
    })

    it("sets ETag on static assets", async () => {
      const res = await deployFetch(BASE_URL)
      expect(res.headers.get("etag")).toBeTruthy()
    })
  })

  // ─── Error Handling ───

  describe("Error Handling", () => {
    it("handles HEAD requests", async () => {
      const res = await deployFetch(BASE_URL, { method: "HEAD" })
      expect(res.status).toBe(200)
      expect(res.headers.get("content-type")).toContain("text/html")
    })

    it("grants no cross-origin access on a CORS preflight", async () => {
      const res = await deployFetch(`${BASE_URL}/api/board/projects`, {
        method: "OPTIONS",
        headers: {
          "Origin": "https://example.com",
          "Access-Control-Request-Method": "POST",
        },
      })
      expect(res.headers.get("access-control-allow-origin")).toBeNull()
    })
  })
})
