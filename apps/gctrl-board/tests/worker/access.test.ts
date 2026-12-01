/**
 * Cloudflare Access JWT check — verifier unit tests plus the Worker gate.
 * Runs in workerd so WebCrypto behaves as it does in production.
 */
import { env } from "cloudflare:test"
import { beforeAll, describe, expect, it, vi } from "vitest"
import { accessConfig, makeAccessVerifier, normalizeIssuer } from "../../src/access"
import { type Env, makeWorker } from "../../src/worker"
import { ACCESS_ENV, AUD, makeSigner, NOW_S, type Signer, TEAM, validClaims } from "./fixtures/access"

let signer: Signer
let otherSigner: Signer

beforeAll(async () => {
  signer = await makeSigner("kid-1")
  // Same kid, different key: a forged token that names a trusted kid.
  otherSigner = await makeSigner("kid-1")
})

const verifierWith = (jwks = () => signer.jwks, nowS = NOW_S) => {
  const fetchJwks = vi.fn(async (_url: string) => jwks())
  const verifier = makeAccessVerifier({ fetchJwks, now: () => nowS * 1000 })
  return { verifier, fetchJwks }
}

const req = (headers: Record<string, string> = {}) =>
  new Request("https://board.example/api/board/projects", { headers })

describe("accessConfig", () => {
  it("is fail-closed when nothing is configured", () => {
    expect(accessConfig({}).kind).toBe("unconfigured")
  })

  it("allows anonymous only with ALLOW_ANONYMOUS=true and no Access vars", () => {
    expect(accessConfig({ ALLOW_ANONYMOUS: "true" }).kind).toBe("anonymous")
    expect(accessConfig({ ALLOW_ANONYMOUS: "1" }).kind).toBe("unconfigured")
  })

  it("refuses a half-configured Access setup even with ALLOW_ANONYMOUS", () => {
    expect(accessConfig({ ACCESS_TEAM_DOMAIN: TEAM, ALLOW_ANONYMOUS: "true" }).kind).toBe("unconfigured")
    expect(accessConfig({ ACCESS_AUD: AUD, ALLOW_ANONYMOUS: "true" }).kind).toBe("unconfigured")
  })

  it("enforces Access when configured, regardless of ALLOW_ANONYMOUS", () => {
    const cfg = accessConfig({ ...ACCESS_ENV, ALLOW_ANONYMOUS: "true" })
    expect(cfg).toEqual({ kind: "access", issuer: TEAM, audiences: [AUD] })
  })

  it("normalizes the team domain to an https issuer", () => {
    expect(normalizeIssuer("test-team.cloudflareaccess.com")).toBe(TEAM)
    expect(normalizeIssuer(`${TEAM}/`)).toBe(TEAM)
    expect(normalizeIssuer("http://test-team.cloudflareaccess.com")).toBeNull()
    expect(normalizeIssuer(`${TEAM}/path`)).toBeNull()
  })
})

describe("makeAccessVerifier", () => {
  it("accepts a valid token from the assertion header", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims())
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: true, identity: { sub: "user-1", email: "operator@example.com" } })
  })

  it("accepts a valid token from the CF_Authorization cookie", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims())
    const d = await verifier.authorize(req({ Cookie: `theme=dark; CF_Authorization=${token}` }), ACCESS_ENV)
    expect(d.ok).toBe(true)
  })

  it("rejects a missing token", async () => {
    const { verifier, fetchJwks } = verifierWith()
    const d = await verifier.authorize(req(), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "missing token" })
    expect(fetchJwks).not.toHaveBeenCalled()
  })

  it("rejects an expired token", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims({ exp: NOW_S - 3600 }))
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "expired" })
  })

  it("rejects a token for another application audience", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims({ aud: ["some-other-app"] }))
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "wrong audience" })
  })

  it("rejects a token from another issuer", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims({ iss: "https://other.cloudflareaccess.com" }))
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "wrong issuer" })
  })

  it("rejects a token signed by a key outside the JWKS", async () => {
    const { verifier } = verifierWith()
    const token = await otherSigner.sign(validClaims())
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "bad signature" })
  })

  it("rejects a token whose payload was altered after signing", async () => {
    const { verifier } = verifierWith()
    const [h, , s] = (await signer.sign(validClaims())).split(".")
    const forged = btoa(JSON.stringify(validClaims({ email: "attacker@example.com" })))
      .replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": `${h}.${forged}.${s}` }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "bad signature" })
  })

  it("rejects tokens that are not RS256", async () => {
    const { verifier } = verifierWith()
    const none = await signer.sign(validClaims(), { alg: "none" })
    const hs = await signer.sign(validClaims(), { alg: "HS256" })
    for (const token of [none, hs]) {
      const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
      expect(d).toEqual({ ok: false, reason: "unsupported alg" })
    }
  })

  it("rejects malformed tokens", async () => {
    const { verifier } = verifierWith()
    for (const token of ["abc", "a.b", "a.b.c.d", "!!.??.**"]) {
      const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
      expect(d).toEqual({ ok: false, reason: "malformed token" })
    }
  })

  it("rejects every request when Access is not configured", async () => {
    const { verifier } = verifierWith()
    const token = await signer.sign(validClaims())
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), {})
    expect(d).toEqual({ ok: false, reason: "access not configured" })
  })

  it("fetches the team JWKS once and reuses it", async () => {
    const { verifier, fetchJwks } = verifierWith()
    const token = await signer.sign(validClaims())
    for (let i = 0; i < 3; i++) {
      const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
      expect(d.ok).toBe(true)
    }
    expect(fetchJwks).toHaveBeenCalledTimes(1)
    expect(fetchJwks).toHaveBeenCalledWith(`${TEAM}/cdn-cgi/access/certs`)
  })

  it("does not refetch the JWKS on every unknown kid", async () => {
    const { verifier, fetchJwks } = verifierWith()
    const good = await signer.sign(validClaims())
    await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": good }), ACCESS_ENV)
    const unknown = await signer.sign(validClaims(), { kid: "rotated-away" })
    for (let i = 0; i < 5; i++) {
      const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": unknown }), ACCESS_ENV)
      expect(d).toEqual({ ok: false, reason: "unknown signing key" })
    }
    expect(fetchJwks).toHaveBeenCalledTimes(1)
  })

  it("rejects when the JWKS cannot be fetched", async () => {
    const { verifier } = verifierWith(() => {
      throw new Error("network down")
    })
    const token = await signer.sign(validClaims())
    const d = await verifier.authorize(req({ "Cf-Access-Jwt-Assertion": token }), ACCESS_ENV)
    expect(d).toEqual({ ok: false, reason: "unknown signing key" })
  })
})

describe("Worker Access gate", () => {
  const worker = () => {
    const { verifier } = verifierWith()
    return makeWorker({ access: verifier })
  }
  const accessEnv = (): Env => ({ ...(env as unknown as Env), ALLOW_ANONYMOUS: undefined, ...ACCESS_ENV })

  const get = (w: ReturnType<typeof makeWorker>, e: Env, path: string, headers: Record<string, string> = {}) =>
    w.fetch(new Request(`https://board.example${path}`, { headers }), e)

  it("returns 401 for /api/* without a token", async () => {
    const res = await get(worker(), accessEnv(), "/api/board/projects")
    expect(res.status).toBe(401)
    expect(await res.json()).toEqual({ error: "unauthorized" })
  })

  it("returns 401 for an expired token", async () => {
    const token = await signer.sign(validClaims({ exp: NOW_S - 3600 }))
    const res = await get(worker(), accessEnv(), "/api/board/issues", { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(401)
  })

  it("returns 401 for a token with the wrong audience", async () => {
    const token = await signer.sign(validClaims({ aud: ["some-other-app"] }))
    const res = await get(worker(), accessEnv(), "/api/board/issues", { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(401)
  })

  it("serves /api/* for a valid token", async () => {
    const token = await signer.sign(validClaims())
    const res = await get(worker(), accessEnv(), "/api/board/projects", { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(200)
    expect(Array.isArray(await res.json())).toBe(true)
  })

  it("returns 401 when Access is unconfigured and ALLOW_ANONYMOUS is unset", async () => {
    const e: Env = { ...(env as unknown as Env), ALLOW_ANONYMOUS: undefined }
    const res = await get(worker(), e, "/api/board/projects")
    expect(res.status).toBe(401)
  })

  it("returns 401 before the kernel allowlist and the unknown-route 404", async () => {
    const e = { ...accessEnv(), KERNEL_URL: "https://kernel.example", KERNEL_API_TOKEN: "t" }
    for (const path of ["/api/net/stats", "/api/agents", "/api/does-not-exist"]) {
      const res = await get(worker(), e, path)
      expect(res.status).toBe(401)
    }
  })

  it("serves the SPA shell without a token", async () => {
    const res = await get(worker(), accessEnv(), "/")
    expect(res.status).toBe(200)
  })
})
