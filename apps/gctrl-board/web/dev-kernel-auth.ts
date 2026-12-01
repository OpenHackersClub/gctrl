/**
 * Kernel API token for the Vite dev proxy.
 *
 * The browser never holds the token: the dev server reads it here and adds
 * `Authorization: Bearer <token>` to each `/api/*` request it proxies to the
 * kernel. The token is `$GCTRL_API_TOKEN` when set, else the `api-token`
 * file the kernel creates in its data directory (mirrors
 * `gctrl_core::gctrl_data_dir`).
 *
 * Only same-origin requests (no `Origin`, or an `Origin` whose host matches
 * the request's `Host`) get the token, so a page on another site that
 * sends a simple request to the dev server does not reach the kernel with
 * the operator's credential.
 */
import { existsSync, readFileSync } from "node:fs"
import type { IncomingMessage } from "node:http"
import { homedir } from "node:os"
import { join } from "node:path"

const tokenPath = (): string => {
  const home = process.env.HOME ?? homedir()
  const legacy = join(home, ".local/share/gctrl")
  if (process.platform !== "darwin") return join(legacy, "api-token")
  const native = join(home, "Library/Application Support/gctrl")
  const dir = !existsSync(native) && existsSync(join(legacy, "gctrl.duckdb")) ? legacy : native
  return join(dir, "api-token")
}

/** Read per request: the kernel may create the file after Vite starts. */
export const kernelToken = (): string | undefined => {
  const fromEnv = process.env.GCTRL_API_TOKEN?.trim()
  if (fromEnv) return fromEnv
  try {
    return readFileSync(tokenPath(), "utf8").trim() || undefined
  } catch {
    return undefined
  }
}

export const isSameOrigin = (req: IncomingMessage): boolean => {
  const origin = req.headers.origin
  if (!origin) return true
  try {
    return new URL(origin).host === req.headers.host
  } catch {
    return false
  }
}

/** `proxyReq` / `proxyReqWs` listener for the `/api` proxy entry. */
export const injectKernelToken = (
  proxyReq: { setHeader(name: string, value: string): unknown },
  req: IncomingMessage,
): void => {
  const token = kernelToken()
  if (token && isSameOrigin(req)) {
    proxyReq.setHeader("authorization", `Bearer ${token}`)
  }
}
