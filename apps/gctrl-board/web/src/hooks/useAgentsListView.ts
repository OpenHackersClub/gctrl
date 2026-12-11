import { useCallback, useEffect, useState } from "react"
import {
  type AgentLayout,
  type AgentsView,
  agentsViewSearch,
  clickSort,
  LAYOUT_KEY,
  type ListTab,
  parseAgentsView,
  parseLayout,
  type SortKey,
} from "../lib/agent-list"

function loadStoredLayout(): AgentLayout | null {
  try {
    return typeof window !== "undefined" ? parseLayout(window.localStorage.getItem(LAYOUT_KEY)) : null
  } catch {
    return null
  }
}

function saveStoredLayout(layout: AgentLayout): void {
  try {
    window.localStorage.setItem(LAYOUT_KEY, layout)
  } catch {
    // Storage unavailable (private mode): the layout lasts for this visit.
  }
}

export interface AgentsListViewControls extends AgentsView {
  setLayout: (layout: AgentLayout) => void
  setTab: (tab: ListTab) => void
  sortBy: (key: SortKey) => void
}

/**
 * Keeps the `/agents` layout (`kanban` or `list`), active list tab, and sort
 * order synchronized across React state, `localStorage`, and URL query params.
 */
export function useAgentsListView(): AgentsListViewControls {
  const [view, setView] = useState<AgentsView>(() =>
    parseAgentsView(typeof window !== "undefined" ? window.location.search : "", loadStoredLayout()),
  )

  useEffect(() => {
    saveStoredLayout(view.layout)
    const nextSearch = agentsViewSearch(view, window.location.search)
    if (window.location.search !== nextSearch) {
      window.history.replaceState(null, "", `${window.location.pathname}${nextSearch}`)
    }
  }, [view])

  useEffect(() => {
    const onPopState = () => {
      setView(parseAgentsView(window.location.search, loadStoredLayout()))
    }
    window.addEventListener("popstate", onPopState)
    return () => window.removeEventListener("popstate", onPopState)
  }, [])

  const setLayout = useCallback(
    (layout: AgentLayout) => {
      if (view.layout === layout) return
      const next: AgentsView = { ...view, layout }
      saveStoredLayout(layout)
      // A layout change is a navigation: Back returns to the previous layout.
      const nextSearch = agentsViewSearch(next, window.location.search)
      window.history.pushState(null, "", `${window.location.pathname}${nextSearch}`)
      setView(next)
    },
    [view],
  )

  const setTab = useCallback((tab: ListTab) => {
    setView((prev) => (prev.tab === tab ? prev : { ...prev, tab }))
  }, [])

  const sortBy = useCallback((key: SortKey) => {
    setView((prev) => ({ ...prev, sort: clickSort(prev.sort, key) }))
  }, [])

  return { ...view, setLayout, setTab, sortBy }
}
