// Every on-demand page and API route requires a Cloudflare Access JWT
// (`Cf-Access-Jwt-Assertion` header or `CF_Authorization` cookie) for this
// application. Fail-closed: without ACCESS_TEAM_DOMAIN + ACCESS_AUD, requests
// get 401 unless ALLOW_ANONYMOUS="true" (local dev only). Prerendered files
// (robots.txt) are served as static assets and never reach this code.
//
// The Worker env is passed in as a function so this module imports without
// `cloudflare:workers` or Astro's virtual modules and stays unit-testable;
// `src/middleware.ts` wires in the real env.

import type { MiddlewareHandler } from "astro"
import { type AccessEnv, type AccessVerifier, unauthorizedResponse } from "./access.ts"

export const makeAccessMiddleware =
  (verifier: AccessVerifier, readEnv: () => AccessEnv): MiddlewareHandler =>
  async (context, next) => {
    if (context.isPrerendered) return next()
    const decision = await verifier.authorize(context.request, readEnv())
    if (!decision.ok) return unauthorizedResponse()
    return next()
  }
