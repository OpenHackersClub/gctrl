import type { APIRoute } from "astro"
import { env } from "cloudflare:workers"
import { dismissSuggestion } from "../../../../lib/events.ts"

export const prerender = false

export const POST: APIRoute = async ({ params, redirect }) => {
  const slug = String(params.slug ?? "")
  const result = await dismissSuggestion(env.VAULT, slug)
  const msg = `${result.ok ? "✓" : "✗"} ${slug}: ${result.message}`
  return redirect(`/events/?msg=${encodeURIComponent(msg)}`, 303)
}
