/// <reference types="astro/client" />
/// <reference types="@cloudflare/workers-types" />

// Worker bindings and vars, read with `import { env } from "cloudflare:workers"`.
declare namespace Cloudflare {
  interface Env {
    VAULT: R2Bucket
    /** Cloudflare Access team domain, e.g. `https://<team>.cloudflareaccess.com`. */
    ACCESS_TEAM_DOMAIN?: string
    /** Cloudflare Access application audience (AUD) tag. */
    ACCESS_AUD?: string
    /** `"true"` serves pages without Access when no Access var is set. Local dev only. */
    ALLOW_ANONYMOUS?: string
  }
}
