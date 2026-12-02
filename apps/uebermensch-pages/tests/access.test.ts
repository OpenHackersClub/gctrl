import type { APIContext, MiddlewareNext } from "astro"
import { beforeAll, describe, expect, it, vi } from "vitest"
import { type AccessEnv, makeAccessVerifier } from "../src/lib/access.ts"
import { makeAccessMiddleware } from "../src/lib/access-middleware.ts"

const TEAM = "https://test-team.cloudflareaccess.com"
const AUD = "test-aud-tag"
const NOW_S = 1_800_000_000
const ACCESS_ENV: AccessEnv = { ACCESS_TEAM_DOMAIN: TEAM, ACCESS_AUD: AUD }

const b64url = (bytes: Uint8Array): string =>
  Buffer.from(bytes).toString("base64url")
const b64urlJson = (v: unknown): string => b64url(new TextEncoder().encode(JSON.stringify(v)))

let sign: (claims: Record<string, unknown>) => Promise<string>
let jwks: { keys: JsonWebKey[] }

beforeAll(async () => {
  const pair = (await crypto.subtle.generateKey(
    { name: "RSASSA-PKCS1-v1_5", modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: "SHA-256" },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair
  const pub = await crypto.subtle.exportKey("jwk", pair.publicKey)
  jwks = { keys: [{ kty: "RSA", n: pub.n, e: pub.e, alg: "RS256", kid: "k1" } as JsonWebKey] }
  sign = async (claims) => {
    const input = `${b64urlJson({ alg: "RS256", kid: "k1", typ: "JWT" })}.${b64urlJson(claims)}`
    const sig = await crypto.subtle.sign("RSASSA-PKCS1-v1_5", pair.privateKey, new TextEncoder().encode(input))
    return `${input}.${b64url(new Uint8Array(sig))}`
  }
})

const claims = (o: Record<string, unknown> = {}) => ({
  iss: TEAM,
  aud: [AUD],
  sub: "u1",
  email: "operator@example.com",
  iat: NOW_S - 10,
  exp: NOW_S + 3600,
  ...o,
})

const run = async (env: AccessEnv | undefined, headers: Record<string, string> = {}, isPrerendered = false) => {
  const verifier = makeAccessVerifier({ fetchJwks: async () => jwks, now: () => NOW_S * 1000 })
  const middleware = makeAccessMiddleware(verifier, () => env ?? {})
  const next = vi.fn<MiddlewareNext>(async () => new Response("page", { status: 200 }))
  const context = {
    request: new Request("https://pages.example/briefs/2026-04-23", { headers }),
    locals: {},
    isPrerendered,
  } as unknown as APIContext
  const res = (await middleware(context, next)) as Response
  return { res, next }
}

describe("Access middleware", () => {
  it("serves the page for a valid token", async () => {
    const token = await sign(claims())
    const { res, next } = await run(ACCESS_ENV, { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(200)
    expect(next).toHaveBeenCalledOnce()
  })

  it("accepts the CF_Authorization cookie", async () => {
    const token = await sign(claims())
    const { res } = await run(ACCESS_ENV, { Cookie: `CF_Authorization=${token}` })
    expect(res.status).toBe(200)
  })

  it("returns 401 without a token", async () => {
    const { res, next } = await run(ACCESS_ENV)
    expect(res.status).toBe(401)
    expect(next).not.toHaveBeenCalled()
  })

  it("returns 401 for an expired token", async () => {
    const token = await sign(claims({ exp: NOW_S - 3600 }))
    const { res } = await run(ACCESS_ENV, { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(401)
  })

  it("returns 401 for the wrong audience", async () => {
    const token = await sign(claims({ aud: ["another-app"] }))
    const { res } = await run(ACCESS_ENV, { "Cf-Access-Jwt-Assertion": token })
    expect(res.status).toBe(401)
  })

  it("returns 401 when Access is not configured", async () => {
    const token = await sign(claims())
    for (const env of [undefined, {}, { ACCESS_TEAM_DOMAIN: TEAM, ALLOW_ANONYMOUS: "true" }]) {
      const { res } = await run(env, { "Cf-Access-Jwt-Assertion": token })
      expect(res.status).toBe(401)
    }
  })

  it("serves pages with ALLOW_ANONYMOUS=true and no Access vars", async () => {
    const { res } = await run({ ALLOW_ANONYMOUS: "true" })
    expect(res.status).toBe(200)
  })

  it("leaves prerendered routes alone", async () => {
    const { res } = await run(undefined, {}, true)
    expect(res.status).toBe(200)
  })
})
