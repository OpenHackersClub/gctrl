/**
 * Test-only Cloudflare Access signer: an RSA key pair, its JWKS, and a helper
 * that mints RS256 tokens with chosen claims. Runs on WebCrypto in workerd.
 */
import type { Jwks } from "../../../src/access"

export const TEAM = "https://test-team.cloudflareaccess.com"
export const AUD = "test-aud-tag"
export const NOW_S = 1_800_000_000

const b64url = (bytes: Uint8Array): string => {
  let bin = ""
  for (const b of bytes) bin += String.fromCharCode(b)
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")
}

const b64urlJson = (value: unknown): string =>
  b64url(new TextEncoder().encode(JSON.stringify(value)))

export interface Signer {
  readonly kid: string
  readonly jwks: Jwks
  readonly sign: (
    claims: Record<string, unknown>,
    header?: Record<string, unknown>,
  ) => Promise<string>
}

export const makeSigner = async (kid = "test-kid"): Promise<Signer> => {
  const pair = (await crypto.subtle.generateKey(
    {
      name: "RSASSA-PKCS1-v1_5",
      modulusLength: 2048,
      publicExponent: new Uint8Array([1, 0, 1]),
      hash: "SHA-256",
    },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair
  const pub = (await crypto.subtle.exportKey("jwk", pair.publicKey)) as JsonWebKey
  return {
    kid,
    jwks: { keys: [{ kty: "RSA", n: pub.n, e: pub.e, alg: "RS256", use: "sig", kid }] },
    sign: async (claims, header = {}) => {
      const signingInput = `${b64urlJson({ alg: "RS256", kid, typ: "JWT", ...header })}.${b64urlJson(claims)}`
      const sig = await crypto.subtle.sign(
        "RSASSA-PKCS1-v1_5",
        pair.privateKey,
        new TextEncoder().encode(signingInput),
      )
      return `${signingInput}.${b64url(new Uint8Array(sig))}`
    },
  }
}

/** Claims of a valid Access app token at NOW_S. */
export const validClaims = (overrides: Record<string, unknown> = {}): Record<string, unknown> => ({
  iss: TEAM,
  aud: [AUD],
  sub: "user-1",
  email: "operator@example.com",
  iat: NOW_S - 60,
  nbf: NOW_S - 60,
  exp: NOW_S + 3600,
  type: "app",
  ...overrides,
})

export const ACCESS_ENV = { ACCESS_TEAM_DOMAIN: TEAM, ACCESS_AUD: AUD } as const
