import { describe, expect, it } from "vitest"
import { listSuggestions } from "../src/lib/events.ts"
import { renderMarkdown, renderReferencesSection } from "../src/lib/markdown.ts"
import { safeExternalUrl, safeHref } from "../src/lib/safe-url.ts"

const body = (md: string): string => renderMarkdown(md).html

describe("safeHref", () => {
  it.each([
    "https://example.com/a?b=c",
    "http://example.com",
    "mailto:someone@example.com",
    "/wiki/2026-04-22--boj",
    "#ref-1",
    "relative/path",
    "//example.com/x",
  ])("keeps %s", (url) => {
    expect(safeHref(url)).toBe(url)
  })

  it.each([
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    " javascript:alert(1)",
    "java\tscript:alert(1)",
    "java\nscript:alert(1)",
    "\u0001javascript:alert(1)",
    "data:text/html,<script>alert(1)</script>",
    "vbscript:msgbox(1)",
    "file:///etc/passwd",
    "",
  ])("drops %j", (url) => {
    expect(safeHref(url)).toBeNull()
  })
})

describe("safeExternalUrl", () => {
  it("keeps absolute http(s) and mailto URLs", () => {
    expect(safeExternalUrl("https://example.com/x")).toBe("https://example.com/x")
    expect(safeExternalUrl("mailto:a@example.com")).toBe("mailto:a@example.com")
  })

  it("drops other schemes, relative URLs and non-strings", () => {
    expect(safeExternalUrl("javascript:alert(1)")).toBeNull()
    expect(safeExternalUrl("data:text/html,x")).toBeNull()
    expect(safeExternalUrl("/relative")).toBeNull()
    expect(safeExternalUrl(42)).toBeNull()
    expect(safeExternalUrl(undefined)).toBeNull()
  })
})

describe("renderMarkdown escapes untrusted content", () => {
  it("renders block-level raw HTML as text", () => {
    const html = body(`<script>alert(1)</script>\n\nafter`)
    expect(html).not.toContain("<script>")
    expect(html).toContain("&lt;script&gt;alert(1)&lt;/script&gt;")
  })

  it("renders inline raw HTML as text", () => {
    const html = body(`Hello <img src=x onerror="alert(1)"> world`)
    expect(html).not.toContain("<img")
    expect(html).toContain("&lt;img src=x onerror=&quot;alert(1)&quot;&gt;")
  })

  it("drops the anchor for a javascript: link and keeps its text", () => {
    const html = body(`[click me](javascript:alert(1))`)
    expect(html).not.toContain("<a")
    expect(html).not.toContain("javascript:")
    expect(html).toContain("click me")
  })

  it("drops data: links and images", () => {
    const html = body(`[x](data:text/html,hi) ![y](data:image/svg+xml,hi)`)
    expect(html).not.toContain("href=")
    expect(html).not.toContain("<img")
  })

  it("keeps entity-encoded schemes inert", () => {
    const html = body(`[x](&#106;avascript:alert(1))`)
    expect(html).not.toMatch(/href="&#106;/)
    expect(html).not.toMatch(/href="javascript:/i)
  })

  it("keeps http(s), mailto, relative and wikilink targets", () => {
    const html = body(
      `[a](https://example.com/?q=1&r=2) [b](mailto:a@example.com) [c](/briefs/2026-04-23) [[2026-04-22--boj]]`,
    )
    expect(html).toContain('href="https://example.com/?q=1&amp;r=2"')
    expect(html).toContain('href="mailto:a@example.com"')
    expect(html).toContain('href="/briefs/2026-04-23"')
    expect(html).toContain('href="/wiki/2026-04-22--boj"')
  })

  it("escapes quotes in link targets", () => {
    const html = body(`[x](https://example.com/"onmouseover="alert(1))`)
    expect(html).not.toContain('"onmouseover="')
  })
})

describe("references", () => {
  const ref = {
    n: 1,
    title: "Source",
    domain: "example.com",
    accessed_at: "2026-04-22",
  }

  it("links an http(s) canonical_url", () => {
    const html = renderReferencesSection([{ ...ref, canonical_url: "https://example.com/a" }])
    expect(html).toContain('href="https://example.com/a"')
  })

  it("omits the link for a javascript: canonical_url", () => {
    const html = renderReferencesSection([{ ...ref, canonical_url: "javascript:alert(1)" }])
    expect(html).not.toContain("javascript:")
    expect(html).toContain("<strong>Source</strong>")
  })

  it("filters canonical_url from frontmatter references", () => {
    const html = body(`---
references:
  - n: 1
    title: Bad
    canonical_url: "javascript:alert(document.domain)"
    domain: example.com
    accessed_at: "2026-04-22"
---

Claim [1].
`)
    expect(html).not.toContain("javascript:")
    expect(html).toContain('<li id="ref-1">')
  })
})

describe("event suggestions", () => {
  const event = (url: string) => `---
slug: meetup
title: Meetup
starts_at: "2026-05-01T18:00:00Z"
tz: UTC
status: tentative
links:
  - url: "${url}"
---
`
  const bucket = (raw: string): R2Bucket =>
    ({
      async list() {
        return {
          objects: [{ key: "calendar/suggested/2026-05-01--meetup.md", uploaded: new Date() }],
          truncated: false,
          delimitedPrefixes: [],
        }
      },
      async get() {
        return { async text() { return raw } }
      },
    }) as unknown as R2Bucket

  it("keeps an https event url", async () => {
    const [s] = await listSuggestions(bucket(event("https://example.com/meetup")))
    expect(s?.url).toBe("https://example.com/meetup")
  })

  it("drops a javascript: event url", async () => {
    const [s] = await listSuggestions(bucket(event("javascript:alert(1)")))
    expect(s?.title).toBe("Meetup")
    expect(s?.url).toBeNull()
  })
})
