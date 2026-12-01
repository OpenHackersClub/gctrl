// URL checks for values rendered into `href`/`src` attributes. Vault content
// is synced from R2 and is not trusted: a `javascript:` or `data:` URL in a
// markdown link, a reference's `canonical_url` or an event's `url` would run
// script in this origin when clicked.

const ALLOWED_SCHEMES: ReadonlySet<string> = new Set(["http", "https", "mailto"])

// Browsers drop ASCII tab/newline anywhere in a URL and C0 controls or spaces
// at its ends before reading the scheme; removing every such character here
// means the scheme seen below is never laxer than the browser's.
// biome-ignore lint/suspicious/noControlCharactersInRegex: intentional
const IGNORED_CHARS_RE = /[\u0000- \u007f-\u009f]/g
const SCHEME_RE = /^([a-z][a-z0-9+.-]*):/i

const schemeOf = (url: string): string | null => {
  const m = SCHEME_RE.exec(url.replace(IGNORED_CHARS_RE, ""))
  return m?.[1] ? m[1].toLowerCase() : null
}

/**
 * `url` when it is safe as a link target inside rendered markdown: a relative
 * path, a `#fragment`, or an absolute `http:`, `https:` or `mailto:` URL.
 * Null otherwise.
 */
export const safeHref = (url: string): string | null => {
  const trimmed = url.trim()
  if (trimmed === "") return null
  const scheme = schemeOf(trimmed)
  if (scheme === null) return trimmed
  return ALLOWED_SCHEMES.has(scheme) ? trimmed : null
}

/**
 * `url` when it is an absolute `http:`, `https:` or `mailto:` URL, for fields
 * that name an external resource (`canonical_url`, an event's `url`). Null
 * otherwise, including for relative URLs.
 */
export const safeExternalUrl = (url: unknown): string | null => {
  if (typeof url !== "string") return null
  const trimmed = url.trim()
  const scheme = schemeOf(trimmed)
  if (scheme === null || !ALLOWED_SCHEMES.has(scheme)) return null
  try {
    new URL(trimmed)
  } catch {
    return null
  }
  return trimmed
}
