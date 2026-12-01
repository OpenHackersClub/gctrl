/**
 * Cloudflare Access service-token headers for a deployed Worker behind
 * Access. Set CF_ACCESS_CLIENT_ID and CF_ACCESS_CLIENT_SECRET to a service
 * token admitted by the application's Access policy; both unset means no
 * headers (local mode, or a Worker without Access).
 */
export const accessHeaders = (): Record<string, string> => {
  const id = process.env.CF_ACCESS_CLIENT_ID
  const secret = process.env.CF_ACCESS_CLIENT_SECRET
  return id && secret
    ? { "CF-Access-Client-Id": id, "CF-Access-Client-Secret": secret }
    : {}
}

/**
 * The origin that receives the headers: PREVIEW_URL's, so the token never
 * goes to a third-party origin the page loads (fonts, CDNs).
 */
export const accessOrigin = (): string | null => {
  const url = process.env.PREVIEW_URL
  return url ? new URL(url).origin : null
}
