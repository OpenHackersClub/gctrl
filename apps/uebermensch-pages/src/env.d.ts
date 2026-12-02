/// <reference types="astro/client" />
/// <reference types="@cloudflare/workers-types" />

// Worker bindings, read with `import { env } from "cloudflare:workers"`.
declare namespace Cloudflare {
  interface Env {
    VAULT: R2Bucket
  }
}
