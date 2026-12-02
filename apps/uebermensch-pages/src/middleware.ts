// Access check on every on-demand request; see `lib/access-middleware.ts`.

import { env } from "cloudflare:workers"
import { makeAccessVerifier } from "./lib/access.ts"
import { makeAccessMiddleware } from "./lib/access-middleware.ts"

export const onRequest = makeAccessMiddleware(makeAccessVerifier(), () => env)
