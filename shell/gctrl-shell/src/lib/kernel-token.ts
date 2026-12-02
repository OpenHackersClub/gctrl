/**
 * Kernel API token — client side.
 *
 * Every kernel request carries `Authorization: Bearer <token>`. The token is
 * `$GCTRL_API_TOKEN` when set, else the contents of `<gctrl data dir>/api-token`,
 * the file the kernel creates (mode 0600) next to its default database:
 *   - macOS: `~/Library/Application Support/gctrl/api-token`
 *     (or `~/.local/share/gctrl/` for installs that predate the move)
 *   - Linux: `~/.local/share/gctrl/api-token`
 *
 * The token is sent only to loopback URLs, so a configured endpoint on
 * another host never receives it.
 */
import { existsSync, readFileSync } from "node:fs"
import { homedir } from "node:os"
import { join } from "node:path"

export const API_TOKEN_ENV = "GCTRL_API_TOKEN"
export const API_TOKEN_FILE_NAME = "api-token"

/** Mirrors `gctrl_core::gctrl_data_dir` (kernel/crates/gctrl-core/src/config.rs). */
export const gctrlDataDir = (
  home: string = process.env.HOME ?? homedir(),
  platform: NodeJS.Platform = process.platform,
  exists: (path: string) => boolean = existsSync,
): string => {
  const legacy = join(home, ".local/share/gctrl")
  if (platform !== "darwin") return legacy
  const native = join(home, "Library/Application Support/gctrl")
  if (!exists(native) && exists(join(legacy, "gctrl.duckdb"))) return legacy
  return native
}

export const apiTokenPath = (): string => join(gctrlDataDir(), API_TOKEN_FILE_NAME)

/** `$GCTRL_API_TOKEN`, else the trimmed token file, else `undefined`. */
export const resolveKernelToken = (
  env: Record<string, string | undefined> = process.env,
  path: string = apiTokenPath(),
): string | undefined => {
  const fromEnv = env[API_TOKEN_ENV]?.trim()
  if (fromEnv) return fromEnv
  try {
    const fromFile = readFileSync(path, "utf8").trim()
    return fromFile || undefined
  } catch {
    return undefined
  }
}

const LOOPBACK_HOSTS = new Set(["localhost", "[::1]"])

/** True when `url` parses and names a loopback host. */
export const isLoopbackUrl = (url: string): boolean => {
  let host: string
  try {
    host = new URL(url).hostname.toLowerCase()
  } catch {
    return false
  }
  return LOOPBACK_HOSTS.has(host) || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host)
}

/** The token to send to `url`: resolved only for loopback targets. */
export const kernelTokenFor = (url: string): string | undefined =>
  isLoopbackUrl(url) ? resolveKernelToken() : undefined

/** Message for a 401 from the kernel. */
export const unauthorizedHint = (): string =>
  `Kernel rejected the request: missing or wrong API token. ` +
  `Set ${API_TOKEN_ENV} or check ${apiTokenPath()} (the kernel creates it on start).`
