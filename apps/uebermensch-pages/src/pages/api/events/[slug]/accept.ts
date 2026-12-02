import type { APIRoute } from "astro"
import { env } from "cloudflare:workers"
import { acceptSuggestion } from "../../../../lib/events.ts"

export const prerender = false

export const POST: APIRoute = async ({ params, redirect }) => {
  const slug = String(params.slug ?? "")
  const result = await acceptSuggestion(env.VAULT, slug)
  const msg = `${result.ok ? "✓" : "✗"} ${slug}: ${result.message}`
  return redirect(`/events/?msg=${encodeURIComponent(msg)}`, 303)
}
