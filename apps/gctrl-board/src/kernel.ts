/**
 * Kernel access from the Worker.
 *
 * The Worker calls the kernel HTTP API only when both `KERNEL_URL` and the
 * `KERNEL_API_TOKEN` secret are set, and every call carries
 * `Authorization: Bearer <token>`. Browser requests reach the kernel only
 * through `KERNEL_ROUTES`, an explicit list of the read routes the deployed
 * SPA uses. The upstream request is built from scratch: client cookies,
 * Access headers and any other client header never reach the kernel.
 */

export interface KernelEnv {
  readonly KERNEL_URL?: string
  readonly KERNEL_API_TOKEN?: string
}

export interface KernelTarget {
  readonly baseUrl: string
  readonly token: string
}

/** The kernel to call, or null when either the URL or the token is unset. */
export const kernelTarget = (env: KernelEnv): KernelTarget | null => {
  const baseUrl = env.KERNEL_URL?.trim().replace(/\/+$/, "") ?? ""
  const token = env.KERNEL_API_TOKEN?.trim() ?? ""
  if (baseUrl === "" || token === "") return null
  return { baseUrl, token }
}

/** Headers for a Worker-originated kernel request: only what the kernel needs. */
export const kernelHeaders = (
  target: KernelTarget,
  extra: Readonly<Record<string, string>> = {},
): Headers => {
  const headers = new Headers({ Accept: "application/json", ...extra })
  headers.set("Authorization", `Bearer ${target.token}`)
  return headers
}

/** `fetch` against the kernel with the bearer token; `path` includes any query. */
export const kernelFetch = (
  target: KernelTarget,
  path: string,
  init: { method?: string; headers?: Headers; body?: string } = {},
): Promise<Response> =>
  fetch(`${target.baseUrl}${path}`, {
    method: init.method ?? "GET",
    headers: init.headers ?? kernelHeaders(target),
    body: init.body,
    redirect: "manual",
  })

// ── Browser → kernel allowlist ──

export interface KernelRoute {
  readonly method: "GET" | "POST"
  readonly pattern: RegExp
  /** Extra condition on the request URL; the route matches only when it holds. */
  readonly when?: (url: URL) => boolean
}

const kernelRoute = (
  method: KernelRoute["method"],
  path: string,
  when?: (url: URL) => boolean,
): KernelRoute => ({
  method,
  pattern: new RegExp(`^${path.replace(/:[a-z_]+/g, "[^/]+")}$`),
  when,
})

/**
 * Analytics rollups narrowed by `?kind=` or `?created_by=`. The D1 mirror holds
 * population-wide rollups only (no `created_by` column), so the narrowed view
 * comes from the kernel; the unnarrowed view stays on D1.
 */
export const isNarrowedRollup = (url: URL): boolean => {
  const kind = url.searchParams.get("kind")
  return kind === "internal" || kind === "external" || url.searchParams.has("created_by")
}

/**
 * Kernel routes the deployed SPA reaches through the Worker. Every entry is a
 * read; the two `POST /api/team/*` routes compute a recommendation or render
 * persona prompts and change no state. Routes that start processes, run
 * schedules, drive the desktop or read local agent runs (`/api/agents/*`,
 * `/api/macos/*`, schedule writes, `/api/inbox/*`) are local-only and are not
 * listed.
 */
export const KERNEL_ROUTES: ReadonlyArray<KernelRoute> = [
  kernelRoute("GET", "/api/analytics", isNarrowedRollup),
  kernelRoute("GET", "/api/analytics/cost", isNarrowedRollup),
  kernelRoute("GET", "/api/analytics/spans", isNarrowedRollup),
  kernelRoute("GET", "/api/analytics/latency"),
  kernelRoute("GET", "/api/sessions/stream"),
  kernelRoute("GET", "/api/sessions/:id/stream"),
  kernelRoute("GET", "/api/sessions/:id/tree"),
  kernelRoute("GET", "/api/sessions/:id/prompts"),
  kernelRoute("GET", "/api/contributions"),
  kernelRoute("GET", "/api/net/stats"),
  kernelRoute("GET", "/api/net/domains"),
  kernelRoute("GET", "/api/net/daily"),
  kernelRoute("GET", "/api/net/logs"),
  kernelRoute("GET", "/api/schedules"),
  kernelRoute("GET", "/api/schedules/summary"),
  kernelRoute("GET", "/api/schedules/runs"),
  kernelRoute("GET", "/api/schedules/:id"),
  kernelRoute("GET", "/api/schedules/:id/runs"),
  kernelRoute("POST", "/api/team/recommend"),
  kernelRoute("POST", "/api/team/render"),
]

export const matchKernelRoute = (method: string, url: URL): KernelRoute | null =>
  KERNEL_ROUTES.find(
    (r) => r.method === method && r.pattern.test(url.pathname) && (r.when?.(url) ?? true),
  ) ?? null

/** Largest request body forwarded to the kernel. */
const MAX_FORWARD_BODY_BYTES = 64 * 1024

/** Upstream response headers passed back to the browser. */
const FORWARDED_RESPONSE_HEADERS = ["Content-Type", "Cache-Control"] as const

const jsonError = (error: string, status: number): Response =>
  new Response(JSON.stringify({ error }), {
    status,
    headers: { "Content-Type": "application/json" },
  })

/**
 * Forward one allowlisted browser request to the kernel. The upstream request
 * carries the bearer token, `Accept`, `Last-Event-ID` for SSE resumption and,
 * for POST, a JSON body of at most `MAX_FORWARD_BODY_BYTES`.
 */
export const forwardToKernel = async (
  request: Request,
  url: URL,
  route: KernelRoute,
  target: KernelTarget,
): Promise<Response> => {
  const extra: Record<string, string> = {}
  const accept = request.headers.get("Accept")
  if (accept) extra.Accept = accept
  const lastEventId = request.headers.get("Last-Event-ID")
  if (lastEventId) extra["Last-Event-ID"] = lastEventId

  let body: string | undefined
  if (route.method === "POST") {
    const contentType = request.headers.get("Content-Type") ?? ""
    if (!/^application\/json\b/i.test(contentType)) {
      return jsonError("Content-Type must be application/json", 415)
    }
    const declared = Number(request.headers.get("Content-Length") ?? "0")
    if (declared > MAX_FORWARD_BODY_BYTES) return jsonError("request body too large", 413)
    body = await request.text()
    if (new TextEncoder().encode(body).byteLength > MAX_FORWARD_BODY_BYTES) {
      return jsonError("request body too large", 413)
    }
    extra["Content-Type"] = "application/json"
  }

  let upstream: Response
  try {
    upstream = await kernelFetch(target, url.pathname + url.search, {
      method: route.method,
      headers: kernelHeaders(target, extra),
      body,
    })
  } catch {
    return jsonError("kernel unreachable", 502)
  }

  const headers = new Headers()
  for (const name of FORWARDED_RESPONSE_HEADERS) {
    const value = upstream.headers.get(name)
    if (value) headers.set(name, value)
  }
  return new Response(upstream.body, {
    status: upstream.status,
    statusText: upstream.statusText,
    headers,
  })
}
