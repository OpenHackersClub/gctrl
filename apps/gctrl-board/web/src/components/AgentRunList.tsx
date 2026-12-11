import { useEffect, useMemo, useRef, useState } from "react"
import {
  AGENT_COLUMN_LABELS,
  type AgentColumn,
  cardGoal,
  cardHeadline,
  formatUsage,
  relativeTime,
} from "../lib/agent-lanes"
import {
  AGENT_LAYOUT_LABELS,
  AGENT_LAYOUTS,
  type AgentLayout,
  LIST_TAB_KEYS,
  LIST_TAB_LABELS,
  LIST_TABS,
  type ListRow,
  type ListSort,
  type ListTab,
  listRows,
  moveSelection,
  revealRow,
  type SortKey,
  tabCounts,
  visibleRange,
} from "../lib/agent-list"
import type { AgentRun } from "../types"
import { HARNESS_MARK } from "./AgentRunCard"

const ROW_HEIGHT = 56
const HEADER_HEIGHT = 34
const DEFAULT_VIEWPORT = 640
const OVERSCAN = 8

const FALLBACK_MARK = {
  label: "??",
  className: "bg-zinc-800 text-zinc-400 border-zinc-700",
  title: "Agent",
}

const COLUMN_CHIP: Record<AgentColumn, string> = {
  needs_you: "bg-rose-500/10 text-rose-300 border-rose-500/25",
  running: "bg-amber-500/10 text-amber-300 border-amber-500/25",
  idle: "bg-emerald-500/10 text-emerald-300 border-emerald-500/25",
  resumable: "bg-zinc-900 text-zinc-400 border-zinc-700/80",
  done: "bg-zinc-950 text-zinc-500 border-zinc-800",
}

const COLUMN_DOT: Record<AgentColumn, string> = {
  needs_you: "bg-rose-500 animate-pulse",
  running: "bg-amber-400 animate-pulse",
  idle: "bg-emerald-400",
  resumable: "border border-zinc-500",
  done: "bg-zinc-700",
}

const STATUS_CHIP: Record<string, string> = {
  blocked: "bg-rose-500/10 text-rose-300 border-rose-500/25",
  handoff: "bg-amber-500/10 text-amber-300 border-amber-500/25",
  done: "bg-emerald-500/10 text-emerald-300 border-emerald-500/25",
}

export function AgentLayoutSwitch({
  layout,
  onChange,
}: {
  layout: AgentLayout
  onChange: (layout: AgentLayout) => void
}) {
  return (
    <div className="flex gap-px bg-zinc-800/60 p-px" data-testid="agents-layout-switch">
      {AGENT_LAYOUTS.map((option) => {
        const active = option === layout
        return (
          <button
            key={option}
            type="button"
            data-testid={`agents-layout-${option}`}
            aria-pressed={active}
            onClick={() => onChange(option)}
            className={`px-2.5 py-1 text-[11px] font-mono tracking-wide cursor-pointer transition-colors ${
              active
                ? "bg-emerald-500/15 text-emerald-300"
                : "bg-zinc-900/60 text-zinc-500 hover:text-zinc-300"
            }`}
          >
            {AGENT_LAYOUT_LABELS[option]}
          </button>
        )
      })}
    </div>
  )
}

export interface AgentRunListProps {
  runs: readonly AgentRun[]
  hasData: boolean
  loading: boolean
  error: string | null
  needsYou: ReadonlySet<string>
  hiddenProjects: ReadonlySet<string>
  tab: ListTab
  onTabChange: (tab: ListTab) => void
  sort: ListSort
  onSort: (key: SortKey) => void
  now: Date
  opening: string | null
  onOpen: (run: AgentRun) => void
  selecting: boolean
  selected: ReadonlySet<string>
  queued: ReadonlySet<string>
  onSelect: (run: AgentRun) => void
  inspectedId: string | null
  onInspect: (run: AgentRun) => void
}

export function AgentRunList({
  runs,
  hasData,
  loading,
  error,
  needsYou,
  hiddenProjects,
  tab,
  onTabChange,
  sort,
  onSort,
  now,
  opening,
  onOpen,
  selecting,
  selected,
  queued,
  onSelect,
  inspectedId,
  onInspect,
}: AgentRunListProps) {
  const [cursorId, setCursorId] = useState<string | null>(null)
  const [scrollTop, setScrollTop] = useState(0)
  const [viewportHeight, setViewportHeight] = useState(0)
  const listRef = useRef<HTMLDivElement>(null)
  const scrollRef = useRef<HTMLDivElement>(null)
  const headerRef = useRef<HTMLDivElement>(null)

  const counts = useMemo(
    () => tabCounts(runs, needsYou, hiddenProjects),
    [runs, needsYou, hiddenProjects],
  )
  const rows = useMemo(
    () => listRows(runs, needsYou, hiddenProjects, tab, sort),
    [runs, needsYou, hiddenProjects, tab, sort],
  )

  useEffect(() => {
    const el = scrollRef.current
    if (!el) return
    setViewportHeight(el.clientHeight)
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(() => setViewportHeight(el.clientHeight))
    observer.observe(el)
    return () => observer.disconnect()
  }, [])

  const selectTab = (next: ListTab) => {
    onTabChange(next)
    if (scrollRef.current) scrollRef.current.scrollTop = 0
    setScrollTop(0)
  }

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return
      const active = document.activeElement instanceof HTMLElement ? document.activeElement : null
      if (
        active?.closest(
          'input, textarea, select, [contenteditable="true"], [role="dialog"], [data-testid="agent-detail-pane"]',
        )
      ) {
        return
      }

      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        const ids = rows.map((r) => r.run.id)
        const next = moveSelection(ids, cursorId, e.key === "ArrowDown" ? 1 : -1)
        if (!next) return
        e.preventDefault()
        setCursorId(next)
        listRef.current?.focus({ preventScroll: true })
        const el = scrollRef.current
        if (el) {
          const index = ids.indexOf(next)
          const header = headerRef.current?.offsetHeight || HEADER_HEIGHT
          const nextScroll = revealRow(index, ROW_HEIGHT, el.scrollTop, el.clientHeight, header)
          if (nextScroll !== el.scrollTop) {
            el.scrollTop = nextScroll
            setScrollTop(nextScroll)
          }
        }
        return
      }

      if (e.key === "Enter" || (selecting && e.key === " ")) {
        if (active?.closest("button, a")) return
        if (!cursorId) return
        const row = rows.find((r) => r.run.id === cursorId)
        if (!row) return
        e.preventDefault()
        if (selecting) onSelect(row.run)
        else if (inspectedId !== row.run.id) onInspect(row.run)
      }
    }

    document.addEventListener("keydown", onKeyDown)
    return () => document.removeEventListener("keydown", onKeyDown)
  }, [rows, cursorId, selecting, inspectedId, onSelect, onInspect])

  const effectiveViewport = viewportHeight > 0 ? viewportHeight : DEFAULT_VIEWPORT
  const { start, end } = visibleRange(scrollTop, effectiveViewport, ROW_HEIGHT, rows.length, OVERSCAN)
  const slice = rows.slice(start, end)
  const topPad = start * ROW_HEIGHT
  const bottomPad = Math.max(0, (rows.length - end) * ROW_HEIGHT)

  return (
    <div
      ref={listRef}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the list takes focus so ↑ ↓ Enter act on its rows
      tabIndex={0}
      data-testid="agents-list"
      className="flex-1 min-w-0 flex flex-col min-h-0 focus:outline-none"
    >
      {/* ── Column tabs ── */}
      <div
        role="tablist"
        aria-label="Filter runs by status"
        className="flex items-center gap-1 px-4 py-2 border-b border-zinc-800/60 overflow-x-auto shrink-0"
      >
        {LIST_TABS.map((t) => {
          const active = t === tab
          return (
            <button
              key={t}
              type="button"
              role="tab"
              aria-selected={active}
              data-testid={`agents-tab-${LIST_TAB_KEYS[t]}`}
              onClick={() => selectTab(t)}
              className={`flex items-center gap-1.5 px-2.5 py-1 text-[11px] font-mono cursor-pointer transition-colors shrink-0 ${
                active
                  ? "bg-emerald-500/15 text-emerald-300 border border-emerald-500/30"
                  : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-900 border border-transparent"
              }`}
            >
              <span>{LIST_TAB_LABELS[t]}</span>
              <span className={active ? "text-emerald-300/80" : "text-zinc-600"}>{counts[t]}</span>
            </button>
          )
        })}
      </div>

      {/* ── Header + virtualized rows ── */}
      <div
        ref={scrollRef}
        onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
        className="flex-1 min-h-0 overflow-auto"
      >
        <div className="min-w-[54rem]">
          <div
            ref={headerRef}
            className="flex items-center gap-3 px-4 py-1.5 border-b border-zinc-800 bg-zinc-950/95 backdrop-blur-sm sticky top-0 z-10 text-[11px] font-mono text-zinc-500"
          >
            {selecting && <div className="w-4 shrink-0" />}
            <SortHeader
              label="Status"
              sortKey="status"
              sort={sort}
              onSort={onSort}
              className="w-[6.25rem] shrink-0"
            />
            <div className="flex-1 min-w-[12rem]">Run</div>
            <SortHeader
              label="Project"
              sortKey="project"
              sort={sort}
              onSort={onSort}
              className="w-[7.5rem] shrink min-w-0"
            />
            <div className="w-[15rem] shrink min-w-0">Progress</div>
            <div className="w-[9.5rem] shrink min-w-0">Branch</div>
            <div className="w-[4.25rem] shrink-0">Usage</div>
            <SortHeader
              label="Updated"
              sortKey="updated"
              sort={sort}
              onSort={onSort}
              className="w-[5rem] shrink-0"
            />
            <div className="w-[4.75rem] shrink-0" />
          </div>

          {loading && !hasData ? (
            <p className="text-[13px] font-mono text-zinc-600 px-4 py-8">loading runs…</p>
          ) : !hasData && error ? (
            <p className="text-[13px] font-mono text-zinc-600 px-4 py-8">
              Cannot reach /api/agents: {error}
            </p>
          ) : rows.length === 0 ? (
            <p className="text-[13px] font-mono text-zinc-600 px-4 py-8">
              {hiddenProjects.size > 0
                ? "No runs in this tab for the shown projects."
                : "No runs in this tab."}
            </p>
          ) : (
            <div>
              {topPad > 0 && <div style={{ height: topPad }} aria-hidden="true" />}
              {slice.map((row) => (
                <RunRow
                  key={row.run.id}
                  row={row}
                  now={now}
                  busy={opening === row.run.id}
                  selecting={selecting}
                  selected={selected.has(row.run.id)}
                  inspected={inspectedId === row.run.id}
                  cursor={cursorId === row.run.id}
                  queued={queued.has(row.run.id)}
                  onActivate={(run) => {
                    setCursorId(run.id)
                    listRef.current?.focus({ preventScroll: true })
                    if (selecting) onSelect(run)
                    else onInspect(run)
                  }}
                  onOpen={onOpen}
                />
              ))}
              {bottomPad > 0 && <div style={{ height: bottomPad }} aria-hidden="true" />}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}

function SortHeader({
  label,
  sortKey,
  sort,
  onSort,
  className,
}: {
  label: string
  sortKey: SortKey
  sort: ListSort
  onSort: (key: SortKey) => void
  className: string
}) {
  const active = sort.key === sortKey
  const arrow = !active ? "" : sort.reversed ? " ▴" : " ▾"
  return (
    <button
      type="button"
      data-testid={`agents-sort-${sortKey}`}
      onClick={() => onSort(sortKey)}
      className={`${className} text-left cursor-pointer transition-colors truncate ${
        active ? "text-zinc-200" : "text-zinc-500 hover:text-zinc-200"
      }`}
    >
      {label}
      {arrow}
    </button>
  )
}

function RunRow({
  row,
  now,
  busy,
  selecting,
  selected,
  inspected,
  cursor,
  queued,
  onActivate,
  onOpen,
}: {
  row: ListRow
  now: Date
  busy: boolean
  selecting: boolean
  selected: boolean
  inspected: boolean
  cursor: boolean
  queued: boolean
  onActivate: (run: AgentRun) => void
  onOpen: (run: AgentRun) => void
}) {
  const { run, column } = row
  const harness = HARNESS_MARK[run.harness] ?? FALLBACK_MARK
  const headline = cardHeadline(run)
  const goal = cardGoal(run)
  const usage = formatUsage(run)
  const status = run.progress?.status ?? null
  const stepText = run.progress?.current_step ?? run.progress?.summary ?? null
  const stepsDone = run.progress?.steps_done ?? 0
  const stepsTotal = run.progress?.steps_total ?? 0
  const blocked = run.live === null && !run.cwd_exists
  const terminalAction = run.live ? "Go to iTerm2" : "Resume in iTerm2"
  const tooltip = [
    run.goal ? `Goal: ${run.goal}` : null,
    run.progress?.summary ? `Now: ${run.progress.summary}` : null,
    run.last_prompt ? `Last prompt: ${run.last_prompt}` : null,
    run.cwd,
    run.resume_command ?? (blocked ? "worktree removed" : null),
  ]
    .filter(Boolean)
    .join("\n")

  const borderClass =
    inspected || selected
      ? "border-l-emerald-400 bg-zinc-900/90"
      : cursor
        ? "border-l-zinc-500 bg-zinc-900/60"
        : "border-l-transparent hover:bg-zinc-900/40"

  return (
    // biome-ignore lint/a11y/noStaticElementInteractions lint/a11y/useKeyWithClickEvents: the list's ↑ ↓ Enter handler is the keyboard path to a row
    <div
      style={{ height: ROW_HEIGHT }}
      data-testid={`agent-row-${run.id}`}
      data-list-row={run.id}
      data-cursor={cursor ? "true" : undefined}
      title={tooltip}
      onClick={() => onActivate(run)}
      className={`flex items-center gap-3 px-4 border-b border-zinc-900 border-l-2 cursor-pointer transition-colors ${borderClass} ${
        busy ? "opacity-60 animate-pulse" : ""
      }`}
    >
      {selecting && (
        <input
          type="checkbox"
          readOnly
          tabIndex={-1}
          checked={selected}
          data-testid={`list-select-${run.id}`}
          className="accent-emerald-500 shrink-0 pointer-events-none"
        />
      )}

      {/* Column chip */}
      <div className="w-[6.25rem] shrink-0">
        <span
          className={`inline-flex items-center gap-1.5 px-1.5 py-0.5 text-[10px] font-mono font-semibold border ${COLUMN_CHIP[column]}`}
        >
          <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${COLUMN_DOT[column]}`} />
          <span className="truncate">{AGENT_COLUMN_LABELS[column]}</span>
        </span>
      </div>

      {/* Harness, name, worktree, and goal */}
      <div className="flex-1 min-w-[12rem] flex flex-col justify-center gap-0.5 overflow-hidden">
        <div className="flex items-center gap-1.5 min-w-0">
          <span
            title={harness.title}
            className={`text-[9px] font-mono font-semibold tracking-widest px-1 py-px border shrink-0 ${harness.className}`}
          >
            {harness.label}
          </span>
          <span
            className={`font-mono text-[12px] truncate ${run.name ? "text-zinc-200" : "text-zinc-500"}`}
          >
            {headline}
          </span>
          {run.worktree && (
            <span className="font-mono text-[11px] text-zinc-500 shrink-0">[/{run.worktree}]</span>
          )}
        </div>
        {goal && <p className="text-[11.5px] text-zinc-400 truncate">{goal}</p>}
      </div>

      {/* Project */}
      <div className="w-[7.5rem] shrink min-w-0 font-mono text-[11.5px] text-zinc-300 truncate">
        {run.project_key}
      </div>

      {/* Progress */}
      <div className="w-[15rem] shrink min-w-0 flex flex-col justify-center gap-1 overflow-hidden">
        <div className="flex items-center gap-1.5 min-w-0">
          {status && STATUS_CHIP[status] && (
            <span
              className={`text-[9px] font-mono uppercase tracking-wider px-1 py-px border shrink-0 ${STATUS_CHIP[status]}`}
            >
              {status}
            </span>
          )}
          {stepText ? (
            <span className="text-[11px] text-zinc-400 truncate">{stepText}</span>
          ) : (
            blocked && (
              <span className="text-[10px] font-mono px-1.5 py-px bg-zinc-800 text-zinc-500 border border-zinc-700 truncate">
                worktree removed
              </span>
            )
          )}
        </div>
        {stepsTotal > 0 && (
          <div className="flex items-center gap-1.5">
            <div className="w-28 h-1 bg-zinc-800 overflow-hidden shrink-0">
              <div
                className="h-full bg-emerald-400"
                style={{
                  width: `${Math.min(100, Math.round((Math.min(stepsDone, stepsTotal) / stepsTotal) * 100))}%`,
                }}
              />
            </div>
            <span className="font-mono text-[10px] text-zinc-500">
              {stepsDone}/{stepsTotal}
            </span>
          </div>
        )}
      </div>

      {/* Branch and PR */}
      <div className="w-[9.5rem] shrink min-w-0 flex items-center gap-1.5 overflow-hidden font-mono">
        {run.git_branch && (
          <span className="text-[11px] text-zinc-500 truncate">{run.git_branch}</span>
        )}
        {run.pr && (
          <a
            href={run.pr.url}
            target="_blank"
            rel="noreferrer"
            data-testid={`list-pr-${run.id}`}
            onClick={(e) => e.stopPropagation()}
            className="px-1.5 py-px text-[10px] bg-violet-500/10 text-violet-300 border border-violet-500/20 hover:bg-violet-500/20 shrink-0"
          >
            #{run.pr.number}
          </a>
        )}
      </div>

      {/* Cost or tokens */}
      <div className="w-[4.25rem] shrink-0 font-mono text-[11px] text-zinc-400 truncate">
        {usage ?? ""}
      </div>

      {/* Relative updated_at and gather queue state */}
      <div className="w-[5rem] shrink-0 flex flex-col justify-center font-mono">
        <span className="text-[11px] text-zinc-500 truncate">{relativeTime(run.updated_at, now)}</span>
        {queued && (
          <span
            className="text-[9px] text-amber-300 truncate"
            title="Moves to the gather window when this turn ends"
          >
            waiting to move
          </span>
        )}
      </div>

      {/* Terminal action */}
      <div className="w-[4.75rem] shrink-0 flex justify-end">
        {!selecting && (
          <button
            type="button"
            data-testid={`agent-row-iterm-${run.id}`}
            disabled={blocked || busy}
            onClick={(e) => {
              e.stopPropagation()
              onOpen(run)
            }}
            title={run.resume_command ?? terminalAction}
            aria-label={`${terminalAction}: ${headline}`}
            className="px-1.5 py-0.5 text-[10px] font-mono border border-zinc-700 text-zinc-400 hover:text-emerald-300 hover:border-emerald-500/50 disabled:opacity-30 disabled:cursor-not-allowed cursor-pointer"
          >
            iTerm2 ↗
          </button>
        )}
      </div>
    </div>
  )
}
