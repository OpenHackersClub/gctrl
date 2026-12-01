import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { api } from "../api/client"
import { HARNESS_MARK } from "../components/AgentRunCard"
import { relativeTime } from "../lib/agent-lanes"
import {
  HARNESS_LABEL,
  filterProjects,
  loadLastStart,
  saveLastStart,
  shortenHome,
  startErrorMessage,
  startResultMessage,
} from "../lib/agent-start"
import type { AgentHarness, AgentStartOptions } from "../types"

interface Props {
  onToast: (message: string, type?: "error" | "success") => void
}

/**
 * Start a coding agent: pick a project and a harness, type the first prompt,
 * and the kernel opens a new iTerm2 window on this Space running the agent in
 * the project's checkout. Spec: vault/specs/architecture/apps/agent-panel.md
 * § Start a run.
 */
export function NewAgentPage({ onToast }: Props) {
  const [options, setOptions] = useState<AgentStartOptions | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [query, setQuery] = useState("")
  const [project, setProject] = useState<string | null>(null)
  const [harness, setHarness] = useState<AgentHarness | null>(null)
  const [prompt, setPrompt] = useState("")
  const [starting, setStarting] = useState(false)
  const promptRef = useRef<HTMLTextAreaElement>(null)

  const load = useCallback(() => {
    setError(null)
    api.agents
      .projects()
      .then((opts) => {
        setOptions(opts)
        const last = loadLastStart()
        setProject((cur) => {
          const keys = new Set(opts.projects.map((p) => p.key))
          if (cur && keys.has(cur)) return cur
          if (last.project && keys.has(last.project)) return last.project
          return opts.projects[0]?.key ?? null
        })
        setHarness((cur) => {
          if (cur && opts.harnesses.includes(cur)) return cur
          if (last.harness && opts.harnesses.includes(last.harness)) return last.harness
          return opts.harnesses[0] ?? null
        })
      })
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
  }, [])

  useEffect(load, [load])

  const shown = useMemo(() => filterProjects(options?.projects ?? [], query), [options, query])
  const selected = options?.projects.find((p) => p.key === project) ?? null
  const now = new Date()

  const start = useCallback(async () => {
    if (!project || !harness || starting) return
    setStarting(true)
    try {
      const result = await api.agents.start({ project, harness, prompt })
      const toast = startResultMessage(result, harness, project)
      onToast(toast.message, toast.type)
      if (toast.type === "success") {
        saveLastStart({ project, harness })
        setPrompt("")
      }
    } catch (e) {
      onToast(startErrorMessage(e), "error")
    } finally {
      setStarting(false)
    }
  }, [project, harness, prompt, starting, onToast])

  const moveSelection = (step: 1 | -1) => {
    if (shown.length === 0) return
    const i = shown.findIndex((p) => p.key === project)
    const next = i < 0 ? 0 : Math.min(shown.length - 1, Math.max(0, i + step))
    setProject(shown[next].key)
  }

  return (
    <div className="flex h-[calc(100vh-3.5rem)] min-w-0" data-testid="new-agent-page">
      {/* ── Project ── */}
      <section className="w-[26rem] max-w-[45vw] shrink-0 border-r border-zinc-800/80 flex flex-col min-h-0">
        <div className="px-4 pt-4 pb-2 flex flex-col gap-2">
          <h2 className="text-xs font-display font-semibold tracking-wider text-zinc-400 uppercase">Project</h2>
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                e.preventDefault()
                moveSelection(e.key === "ArrowDown" ? 1 : -1)
              } else if (e.key === "Enter") {
                e.preventDefault()
                if (!shown.some((p) => p.key === project) && shown[0]) setProject(shown[0].key)
                promptRef.current?.focus()
              }
            }}
            placeholder="Filter projects"
            data-testid="new-agent-filter"
            className="w-full px-2.5 py-1.5 bg-zinc-900/80 border border-zinc-800 text-[13px] font-mono text-zinc-200
              placeholder:text-zinc-600 focus:outline-none focus:border-emerald-500/50"
          />
        </div>
        <div className="flex-1 min-h-0 overflow-y-auto px-2 pb-4" role="listbox" aria-label="Projects">
          {error ? (
            <div className="px-2 py-6 text-[13px] font-mono text-rose-400">
              Cannot reach /api/agents/projects: {error}{" "}
              <button type="button" onClick={load} className="underline cursor-pointer text-zinc-300">
                retry
              </button>
            </div>
          ) : !options ? (
            <p className="px-2 py-6 text-[13px] font-mono text-zinc-600">loading projects…</p>
          ) : shown.length === 0 ? (
            <p className="px-2 py-6 text-[13px] font-mono text-zinc-600">
              {options.projects.length === 0
                ? "No projects yet. A project appears once an agent has run in its Git checkout."
                : "No project matches the filter."}
            </p>
          ) : (
            shown.map((p) => {
              const active = p.key === project
              return (
                <button
                  key={p.key}
                  type="button"
                  role="option"
                  aria-selected={active}
                  data-testid={`new-agent-project-${p.key}`}
                  onClick={() => setProject(p.key)}
                  onDoubleClick={() => promptRef.current?.focus()}
                  className={`w-full text-left px-2.5 py-2 flex flex-col gap-0.5 border-l-2 cursor-pointer transition-colors ${
                    active
                      ? "bg-emerald-500/10 border-l-emerald-400"
                      : "border-l-transparent hover:bg-zinc-900/70"
                  }`}
                >
                  <span className="flex items-center gap-2">
                    <span className="text-[13px] font-display font-semibold tracking-wide text-zinc-100">{p.key}</span>
                    {p.live > 0 && (
                      <span className="flex items-center gap-1 text-[10px] font-mono text-emerald-400">
                        <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
                        {p.live} live
                      </span>
                    )}
                    <span className="ml-auto text-[10px] font-mono text-zinc-600">
                      {relativeTime(p.updated_at, now)}
                    </span>
                  </span>
                  <span className="text-[11px] font-mono text-zinc-500 truncate" title={p.dir}>
                    {shortenHome(p.dir)}
                  </span>
                </button>
              )
            })
          )}
        </div>
      </section>

      {/* ── Agent and prompt ── */}
      <form
        className="flex-1 min-w-0 flex flex-col gap-5 p-6 max-w-4xl"
        onSubmit={(e) => {
          e.preventDefault()
          void start()
        }}
      >
        <div className="flex flex-col gap-2">
          <h2 className="text-xs font-display font-semibold tracking-wider text-zinc-400 uppercase">Agent</h2>
          <div className="flex gap-2" role="radiogroup" aria-label="Agent">
            {(options?.harnesses ?? []).map((h) => {
              const mark = HARNESS_MARK[h]
              const active = h === harness
              return (
                <button
                  key={h}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  data-testid={`new-agent-harness-${h}`}
                  onClick={() => setHarness(h)}
                  className={`flex items-center gap-2 px-3 py-2 border text-[13px] font-display tracking-wide cursor-pointer transition-colors ${
                    active
                      ? "border-emerald-500/50 bg-emerald-500/10 text-zinc-100"
                      : "border-zinc-800 text-zinc-400 hover:text-zinc-200 hover:border-zinc-700"
                  }`}
                >
                  <span className={`px-1 text-[10px] font-mono border ${mark.className}`}>{mark.label}</span>
                  {HARNESS_LABEL[h]}
                </button>
              )
            })}
          </div>
        </div>

        <div className="flex flex-col gap-2 flex-1 min-h-0">
          <label
            htmlFor="new-agent-prompt"
            className="text-xs font-display font-semibold tracking-wider text-zinc-400 uppercase"
          >
            Prompt
          </label>
          <textarea
            id="new-agent-prompt"
            ref={promptRef}
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault()
                void start()
              }
            }}
            placeholder="What should the agent do?"
            data-testid="new-agent-prompt"
            className="flex-1 min-h-[12rem] w-full px-3 py-2.5 bg-zinc-900/80 border border-zinc-800 text-[14px] leading-relaxed
              font-mono text-zinc-200 placeholder:text-zinc-600 resize-none focus:outline-none focus:border-emerald-500/50"
          />
        </div>

        <div className="flex items-center gap-4">
          <button
            type="submit"
            disabled={!selected || !harness || starting}
            data-testid="new-agent-start"
            className="shrink-0 whitespace-nowrap px-4 py-2 text-[13px] font-display font-medium tracking-wide
              bg-emerald-500/15 text-emerald-300 border border-emerald-500/35
              hover:bg-emerald-500/25 hover:border-emerald-500/50
              disabled:opacity-30 disabled:cursor-not-allowed transition-all duration-150 cursor-pointer"
          >
            {starting ? "Starting…" : "Start in iTerm2"}
            <span className="ml-2 text-[11px] font-mono text-emerald-500/70">⌘↩</span>
          </button>
          <span className="text-[11px] font-mono text-zinc-500 truncate" data-testid="new-agent-where">
            {selected
              ? `Opens a new iTerm2 window on this Space in ${shortenHome(selected.dir)}`
              : "Pick a project"}
          </span>
        </div>
      </form>
    </div>
  )
}
