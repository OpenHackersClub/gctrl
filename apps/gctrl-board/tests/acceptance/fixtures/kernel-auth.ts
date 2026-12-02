/**
 * Kernel API token for direct test calls to the kernel and the LLM relay.
 *
 * `playwright.config.ts` sets `GCTRL_API_TOKEN` for local runs; the test
 * kernel, the Vite dev proxy and these helpers all read it. The header is
 * attached only to loopback URLs, so remote runs against a preview Worker
 * never receive a local token.
 */
const isLoopback = (url: string): boolean => {
  try {
    const host = new URL(url).hostname
    return host === "localhost" || host === "[::1]" || /^127\./.test(host)
  } catch {
    return false
  }
}

export const kernelAuthHeaders = (url: string): Record<string, string> => {
  const token = process.env.GCTRL_API_TOKEN
  return token && isLoopback(url) ? { Authorization: `Bearer ${token}` } : {}
}
