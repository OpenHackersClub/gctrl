/**
 * Cloudflare Access JWT verification for Worker requests.
 *
 * Access signs an RS256 JWT for every request it lets through and sends it in
 * the `Cf-Access-Jwt-Assertion` header (browsers also carry it in the
 * `CF_Authorization` cookie). The Worker verifies the signature against the
 * team's JWKS (`<issuer>/cdn-cgi/access/certs`), the issuer, the application
 * audience tag and the token lifetime. Verification uses WebCrypto only.
 *
 * Configuration (Worker vars):
 *   ACCESS_TEAM_DOMAIN — team domain, e.g. `https://<team>.cloudflareaccess.com`
 *                        (a bare host is accepted).
 *   ACCESS_AUD         — application audience tag; a comma-separated list
 *                        accepts any of several.
 *   ALLOW_ANONYMOUS    — `"true"` lets requests through when neither Access
 *                        var is set. Local and test runs only; never set it on
 *                        a deployed Worker.
 *
 * Access is fail-closed: with no Access config and no `ALLOW_ANONYMOUS`, or
 * with only one of the two Access vars set, every request is refused.
 *
 * This file is self-contained so it can be copied between Workers unchanged.
 */

export interface AccessEnv {
  readonly ACCESS_TEAM_DOMAIN?: string
  readonly ACCESS_AUD?: string
  readonly ALLOW_ANONYMOUS?: string
}

export interface AccessIdentity {
  readonly sub: string
  readonly email: string | null
}

export type AccessDecision =
  | { readonly ok: true; readonly identity: AccessIdentity | null }
  | { readonly ok: false; readonly reason: string }

export type AccessConfig =
  | { readonly kind: "access"; readonly issuer: string; readonly audiences: ReadonlyArray<string> }
  | { readonly kind: "anonymous" }
  | { readonly kind: "unconfigured" }

export interface Jwks {
  readonly keys: ReadonlyArray<JsonWebKey & { readonly kid?: string }>
}

export type JwksFetcher = (url: string) => Promise<Jwks>

export interface AccessVerifier {
  readonly authorize: (request: Request, env: AccessEnv) => Promise<AccessDecision>
}

export const ACCESS_JWT_HEADER = "Cf-Access-Jwt-Assertion"
export const ACCESS_JWT_COOKIE = "CF_Authorization"

/** Tolerated clock difference between Access and the Worker, in seconds. */
const CLOCK_SKEW_S = 60
/** How long a fetched JWKS is trusted before it is fetched again. */
const JWKS_TTL_MS = 10 * 60 * 1000
/** Minimum gap between refetches triggered by an unknown `kid`. */
const JWKS_MIN_REFRESH_MS = 30 * 1000

const B64URL_RE = /^[A-Za-z0-9_-]*$/

/** `https://<host>` from a team domain given as a URL or a bare host; null when unusable. */
export const normalizeIssuer = (teamDomain: string): string | null => {
  const raw = teamDomain.trim().replace(/\/+$/, "")
  if (raw === "") return null
  const withScheme = /^[a-z][a-z0-9+.-]*:\/\//i.test(raw) ? raw : `https://${raw}`
  let url: URL
  try {
    url = new URL(withScheme)
  } catch {
    return null
  }
  if (url.protocol !== "https:" || url.pathname !== "/" || url.search || url.hash) return null
  if (url.username || url.password) return null
  return `https://${url.host}`
}

export const accessConfig = (env: AccessEnv): AccessConfig => {
  const team = env.ACCESS_TEAM_DOMAIN?.trim() ?? ""
  const audiences = (env.ACCESS_AUD ?? "")
    .split(",")
    .map((a) => a.trim())
    .filter((a) => a !== "")
  if (team !== "" && audiences.length > 0) {
    const issuer = normalizeIssuer(team)
    return issuer ? { kind: "access", issuer, audiences } : { kind: "unconfigured" }
  }
  if (team === "" && audiences.length === 0 && env.ALLOW_ANONYMOUS === "true") {
    return { kind: "anonymous" }
  }
  return { kind: "unconfigured" }
}

/** The Access JWT from the assertion header, else from the `CF_Authorization` cookie. */
export const accessToken = (request: Request): string | null => {
  const header = request.headers.get(ACCESS_JWT_HEADER)?.trim()
  if (header) return header
  const cookie = request.headers.get("Cookie")
  if (!cookie) return null
  for (const part of cookie.split(";")) {
    const eq = part.indexOf("=")
    if (eq < 0) continue
    if (part.slice(0, eq).trim() === ACCESS_JWT_COOKIE) {
      const value = part.slice(eq + 1).trim()
      return value === "" ? null : value
    }
  }
  return null
}

const b64urlToBytes = (s: string): Uint8Array<ArrayBuffer> | null => {
  if (!B64URL_RE.test(s)) return null
  const b64 = s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4)
  try {
    const bin = atob(b64)
    const out = new Uint8Array(bin.length)
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i)
    return out
  } catch {
    return null
  }
}

const decodeJsonSegment = (s: string): Record<string, unknown> | null => {
  const bytes = b64urlToBytes(s)
  if (!bytes) return null
  try {
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes))
    return typeof value === "object" && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null
  } catch {
    return null
  }
}

const defaultFetchJwks: JwksFetcher = async (url) => {
  const res = await fetch(url, { headers: { Accept: "application/json" } })
  if (!res.ok) throw new Error(`JWKS fetch failed: HTTP ${res.status}`)
  return (await res.json()) as Jwks
}

const importRsaKey = (jwk: JsonWebKey): Promise<CryptoKey> =>
  crypto.subtle.importKey(
    "jwk",
    { kty: "RSA", n: jwk.n, e: jwk.e, alg: "RS256", ext: true },
    { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
    false,
    ["verify"],
  )

interface JwksEntry {
  readonly keys: ReadonlyMap<string, CryptoKey>
  readonly fetchedAt: number
}

/**
 * Builds a verifier with its own JWKS cache. The Worker keeps one per isolate,
 * so the JWKS is fetched once per TTL rather than once per request.
 */
export const makeAccessVerifier = (
  opts: { readonly fetchJwks?: JwksFetcher; readonly now?: () => number } = {},
): AccessVerifier => {
  const fetchJwks = opts.fetchJwks ?? defaultFetchJwks
  const now = opts.now ?? Date.now
  const cache = new Map<string, JwksEntry>()
  const inflight = new Map<string, Promise<JwksEntry | null>>()
  const lastAttempt = new Map<string, number>()

  const load = (certsUrl: string): Promise<JwksEntry | null> => {
    const pending = inflight.get(certsUrl)
    if (pending) return pending
    lastAttempt.set(certsUrl, now())
    const p = (async () => {
      try {
        const jwks = await fetchJwks(certsUrl)
        const keys = new Map<string, CryptoKey>()
        for (const jwk of Array.isArray(jwks?.keys) ? jwks.keys : []) {
          if (jwk.kty !== "RSA" || typeof jwk.kid !== "string" || !jwk.n || !jwk.e) continue
          if (jwk.alg !== undefined && jwk.alg !== "RS256") continue
          try {
            keys.set(jwk.kid, await importRsaKey(jwk))
          } catch {
            // Skip keys WebCrypto rejects; the rest of the set stays usable.
          }
        }
        const entry: JwksEntry = { keys, fetchedAt: now() }
        cache.set(certsUrl, entry)
        return entry
      } catch {
        return null
      } finally {
        inflight.delete(certsUrl)
      }
    })()
    inflight.set(certsUrl, p)
    return p
  }

  const keyFor = async (issuer: string, kid: string): Promise<CryptoKey | null> => {
    const certsUrl = `${issuer}/cdn-cgi/access/certs`
    const cached = cache.get(certsUrl)
    const fresh = cached !== undefined && now() - cached.fetchedAt <= JWKS_TTL_MS
    const hit = fresh ? cached.keys.get(kid) : undefined
    if (hit) return hit
    // Missing, stale, or an unknown kid (Access rotated its keys): refetch,
    // at most once per JWKS_MIN_REFRESH_MS. A failed fetch keeps the last set.
    const pending = inflight.get(certsUrl)
    const canFetch = now() - (lastAttempt.get(certsUrl) ?? -Infinity) >= JWKS_MIN_REFRESH_MS
    if (!pending && !canFetch) return cached?.keys.get(kid) ?? null
    const entry = await (pending ?? load(certsUrl))
    return (entry ?? cached)?.keys.get(kid) ?? null
  }

  const verify = async (
    token: string,
    cfg: Extract<AccessConfig, { kind: "access" }>,
  ): Promise<AccessDecision> => {
    const parts = token.split(".")
    if (parts.length !== 3) return { ok: false, reason: "malformed token" }
    const [h, p, s] = parts as [string, string, string]
    const header = decodeJsonSegment(h)
    const payload = decodeJsonSegment(p)
    const signature = b64urlToBytes(s)
    if (!header || !payload || !signature) return { ok: false, reason: "malformed token" }
    if (header.alg !== "RS256") return { ok: false, reason: "unsupported alg" }
    if (typeof header.kid !== "string") return { ok: false, reason: "missing kid" }

    const key = await keyFor(cfg.issuer, header.kid)
    if (!key) return { ok: false, reason: "unknown signing key" }
    const valid = await crypto.subtle.verify(
      "RSASSA-PKCS1-v1_5",
      key,
      signature,
      new TextEncoder().encode(`${h}.${p}`),
    )
    if (!valid) return { ok: false, reason: "bad signature" }

    if (payload.iss !== cfg.issuer) return { ok: false, reason: "wrong issuer" }
    const aud = payload.aud
    const audList = Array.isArray(aud) ? aud : typeof aud === "string" ? [aud] : []
    if (!audList.some((a) => typeof a === "string" && cfg.audiences.includes(a))) {
      return { ok: false, reason: "wrong audience" }
    }
    const nowS = now() / 1000
    if (typeof payload.exp !== "number" || nowS > payload.exp + CLOCK_SKEW_S) {
      return { ok: false, reason: "expired" }
    }
    if (typeof payload.nbf === "number" && nowS < payload.nbf - CLOCK_SKEW_S) {
      return { ok: false, reason: "not yet valid" }
    }
    const sub = typeof payload.sub === "string" ? payload.sub : ""
    const email = typeof payload.email === "string" ? payload.email : null
    return { ok: true, identity: { sub, email } }
  }

  return {
    authorize: async (request, env) => {
      const cfg = accessConfig(env)
      if (cfg.kind === "anonymous") return { ok: true, identity: null }
      if (cfg.kind === "unconfigured") return { ok: false, reason: "access not configured" }
      const token = accessToken(request)
      if (!token) return { ok: false, reason: "missing token" }
      return verify(token, cfg)
    },
  }
}

export const unauthorizedResponse = (): Response =>
  new Response(JSON.stringify({ error: "unauthorized" }), {
    status: 401,
    headers: { "Content-Type": "application/json", "Cache-Control": "no-store" },
  })
