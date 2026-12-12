import type { AgentRun } from "../types"
import { AGENT_COLUMNS, AGENT_COLUMN_LABELS, type AgentColumn, columnFor } from "./agent-lanes"

/**
 * The board's List layout: one row per run, filtered by column tab and sorted
 * by Status, Project or Updated. Spec: agent-panel.md § Board page item 12.
 */

export type AgentLayout = "kanban" | "list"

export const AGENT_LAYOUTS: readonly AgentLayout[] = ["kanban", "list"]

export const AGENT_LAYOUT_LABELS: Record<AgentLayout, string> = { kanban: "Kanban", list: "List" }

/** A tab of the list: every open run, or one column. */
export type ListTab = "open" | AgentColumn

export const LIST_TABS: readonly ListTab[] = ["open", ...AGENT_COLUMNS]

export const LIST_TAB_LABELS: Record<ListTab, string> = { open: "Open", ...AGENT_COLUMN_LABELS }

/** The tab's key in element ids and the URL (`?tab=needs-you`). */
export const LIST_TAB_KEYS: Record<ListTab, string> = {
  open: "open",
  needs_you: "needs-you",
  running: "running",
  idle: "idle",
  resumable: "resumable",
  done: "done",
}

/** Open holds every column but Done; a column tab holds that column. */
export function tabIncludes(tab: ListTab, column: AgentColumn): boolean {
  return tab === "open" ? column !== "done" : tab === column
}

export type SortKey = "status" | "project" | "updated"

const SORT_KEYS: readonly SortKey[] = ["status", "project", "updated"]

export interface ListSort {
  key: SortKey
  reversed: boolean
}

/** Column urgency, then newest first. */
export const DEFAULT_SORT: ListSort = { key: "status", reversed: false }

/** A header click: the same header again reverses, another sorts by it in its natural order. */
export function clickSort(sort: ListSort, key: SortKey): ListSort {
  return sort.key === key ? { key, reversed: !sort.reversed } : { key, reversed: false }
}

export interface ListRow {
  run: AgentRun
  column: AgentColumn
}

const time = (iso: string) => {
  const t = Date.parse(iso)
  return Number.isNaN(t) ? 0 : t
}

/** Runs per tab over the shown projects. */
export function tabCounts(
  runs: readonly AgentRun[],
  needsYou: ReadonlySet<string>,
  hidden: ReadonlySet<string>,
): Record<ListTab, number> {
  const counts: Record<ListTab, number> = { open: 0, needs_you: 0, running: 0, idle: 0, resumable: 0, done: 0 }
  for (const r of runs) {
    if (hidden.has(r.project_key)) continue
    const column = columnFor(r, needsYou)
    counts[column] += 1
    if (tabIncludes("open", column)) counts.open += 1
  }
  return counts
}

const COLUMN_RANK: Record<AgentColumn, number> = {
  needs_you: 0,
  running: 1,
  idle: 2,
  resumable: 3,
  done: 4,
}

/**
 * The rows of `tab` over the shown projects, sorted. Status sorts by column,
 * most urgent first; Project by name; every key then by `updated_at`, newest
 * first, then by id. A reversed sort reverses the whole order.
 */
export function listRows(
  runs: readonly AgentRun[],
  needsYou: ReadonlySet<string>,
  hidden: ReadonlySet<string>,
  tab: ListTab,
  sort: ListSort,
): ListRow[] {
  const rows: (ListRow & { at: number })[] = []
  for (const run of runs) {
    if (hidden.has(run.project_key)) continue
    const column = columnFor(run, needsYou)
    if (tabIncludes(tab, column)) rows.push({ run, column, at: time(run.updated_at) })
  }
  rows.sort((a, b) => {
    const primary =
      sort.key === "status"
        ? COLUMN_RANK[a.column] - COLUMN_RANK[b.column]
        : sort.key === "project"
          ? a.run.project_key.localeCompare(b.run.project_key)
          : 0
    return primary || b.at - a.at || (a.run.id < b.run.id ? -1 : a.run.id > b.run.id ? 1 : 0)
  })
  if (sort.reversed) rows.reverse()
  return rows.map(({ run, column }) => ({ run, column }))
}

/**
 * The id `step` rows from `current`, clamped to the ends; the first id when
 * nothing is selected or the selected row left the list.
 */
export function moveSelection(ids: readonly string[], current: string | null, step: number): string | null {
  if (ids.length === 0) return null
  const at = current === null ? -1 : ids.indexOf(current)
  if (at < 0) return ids[0]
  return ids[Math.min(ids.length - 1, Math.max(0, at + step))]
}

/** Rows to render for a scroll position: the ones in view plus `overscan` on each side. */
export function visibleRange(
  scrollTop: number,
  viewport: number,
  rowHeight: number,
  count: number,
  overscan = 8,
): { start: number; end: number } {
  const first = Math.floor(Math.max(0, scrollTop) / rowHeight)
  const last = Math.ceil((Math.max(0, scrollTop) + Math.max(0, viewport)) / rowHeight)
  return { start: Math.max(0, first - overscan), end: Math.min(count, last + overscan) }
}

/**
 * The scroll position that brings row `index` into view with the least
 * movement, or `scrollTop` unchanged when it is already in view. `header` is
 * the height of the sticky header above the rows.
 */
export function revealRow(
  index: number,
  rowHeight: number,
  scrollTop: number,
  viewport: number,
  header: number,
): number {
  if (viewport <= 0) return scrollTop
  const top = index * rowHeight
  if (top < scrollTop) return top
  const bottom = header + top + rowHeight
  if (bottom > scrollTop + viewport) return Math.min(top, bottom - viewport)
  return scrollTop
}

export interface AgentsView {
  layout: AgentLayout
  tab: ListTab
  sort: ListSort
}

/** The stored layout, so the choice persists across visits. */
export const LAYOUT_KEY = "gctrl.agents.layout"

export function parseLayout(value: string | null): AgentLayout | null {
  return AGENT_LAYOUTS.find((l) => l === value) ?? null
}

function parseTab(value: string | null): ListTab {
  return LIST_TABS.find((t) => LIST_TAB_KEYS[t] === value) ?? "open"
}

function parseSort(value: string | null): ListSort {
  if (!value) return DEFAULT_SORT
  const reversed = value.startsWith("-")
  const key = SORT_KEYS.find((k) => k === (reversed ? value.slice(1) : value))
  return key ? { key, reversed } : DEFAULT_SORT
}

/**
 * The view a URL asks for: `?layout=list&tab=running&sort=-updated`. A URL
 * with no layout falls back to the stored one, then to Kanban.
 */
export function parseAgentsView(search: string, stored: AgentLayout | null): AgentsView {
  const params = new URLSearchParams(search)
  return {
    layout: parseLayout(params.get("layout")) ?? stored ?? "kanban",
    tab: parseTab(params.get("tab")),
    sort: parseSort(params.get("sort")),
  }
}

/**
 * The query string for `view`, keeping parameters other pages own. The layout
 * is always present; the tab and sort only for a list off their defaults.
 */
export function agentsViewSearch(view: AgentsView, search: string): string {
  const params = new URLSearchParams(search)
  params.set("layout", view.layout)
  const list = view.layout === "list"
  if (list && view.tab !== "open") params.set("tab", LIST_TAB_KEYS[view.tab])
  else params.delete("tab")
  const sorted = view.sort.key !== DEFAULT_SORT.key || view.sort.reversed !== DEFAULT_SORT.reversed
  if (list && sorted) params.set("sort", `${view.sort.reversed ? "-" : ""}${view.sort.key}`)
  else params.delete("sort")
  return `?${params.toString()}`
}
