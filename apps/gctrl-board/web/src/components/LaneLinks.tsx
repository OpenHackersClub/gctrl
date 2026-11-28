import { useState } from "react"
import { type LaneLink, relativeTime } from "../lib/agent-lanes"

/** Links shown on the collapsed line before "+N more". */
const SHOWN = 4

const KIND_CLASS: Record<LaneLink["kind"], string> = {
  pr: "text-violet-300 hover:text-violet-200",
  issue: "text-violet-300 hover:text-violet-200",
  report: "text-sky-300 hover:text-sky-200",
}

function Label({ link }: { link: LaneLink }) {
  const tip = [link.title, link.state].filter(Boolean).join(" · ") || undefined
  return link.url ? (
    <a href={link.url} target="_blank" rel="noreferrer" title={tip} className={`shrink-0 ${KIND_CLASS[link.kind]}`}>
      {link.label}
    </a>
  ) : (
    <span title={tip} className="shrink-0 text-zinc-300">
      {link.label}
    </span>
  )
}

/**
 * A project's latest PRs, issues and reports, newest first: one line under
 * the lane header, and the full list with titles and times when expanded.
 * Spec: vault/specs/architecture/apps/agent-panel.md § Board page.
 */
export function LaneLinks({ links, now }: { links: LaneLink[]; now: Date }) {
  const [open, setOpen] = useState(false)
  if (links.length === 0) return null
  const more = links.length - SHOWN
  return (
    <div data-testid="lane-links" className="px-3 pb-1.5 text-[11px] font-mono">
      {/* contain:inline-size keeps a long line from widening the board's scroll width. */}
      <div className="flex items-center gap-3 min-w-0 whitespace-nowrap overflow-hidden [contain:inline-size]">
        <span className="text-zinc-600 shrink-0">↳</span>
        {!open &&
          links.slice(0, SHOWN).map((l) => (
            <span key={l.key} className="flex items-baseline gap-1 shrink-0">
              <Label link={l} />
              {l.state && <span className="text-zinc-500">{l.state}</span>}
            </span>
          ))}
        <button
          type="button"
          data-testid="lane-links-toggle"
          onClick={() => setOpen((v) => !v)}
          className="shrink-0 text-zinc-500 hover:text-zinc-300 cursor-pointer"
        >
          {open ? "▴ less" : more > 0 ? `+${more} more ▾` : "▾"}
        </button>
      </div>
      {open && (
        <ul className="mt-1 space-y-0.5 pl-5">
          {links.map((l) => (
            <li key={l.key} className="flex items-baseline gap-2 min-w-0">
              <Label link={l} />
              {l.state && <span className="text-zinc-500 shrink-0">{l.state}</span>}
              {l.title && <span className="text-zinc-400 font-sans truncate">{l.title}</span>}
              <span className="text-zinc-600 shrink-0 ml-auto pl-2">{relativeTime(l.at, now)}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  )
}
