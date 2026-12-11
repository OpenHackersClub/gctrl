import { useEffect, useState } from "react"
import { api } from "../api/client"
import type { AgentGraphResponse, AgentTaskGraph } from "../lib/agent-graph"
import { AGENTS_POLL_MS } from "./useAgents"

interface Polled<T> {
  data: T | null
  loading: boolean
  error: string | null
}

/**
 * Poll `load` every `AGENTS_POLL_MS` while mounted. The last good response
 * stays on screen when a poll fails; changing `key` starts over with no data.
 */
function usePolled<T>(key: string | null, load: () => Promise<T>): Polled<T> {
  const [state, setState] = useState<Polled<T>>({ data: null, loading: key !== null, error: null })

  useEffect(() => {
    if (key === null) {
      setState({ data: null, loading: false, error: null })
      return
    }
    let cancelled = false
    setState({ data: null, loading: true, error: null })
    const tick = () => {
      load()
        .then((data) => {
          if (!cancelled) setState({ data, loading: false, error: null })
        })
        .catch((e: unknown) => {
          if (!cancelled)
            setState((s) => ({ ...s, loading: false, error: e instanceof Error ? e.message : String(e) }))
        })
    }
    tick()
    const interval = setInterval(tick, AGENTS_POLL_MS)
    return () => {
      cancelled = true
      clearInterval(interval)
    }
  }, [key])

  return state
}

/** `GET /api/agents/graph`, polled while the Network page is shown. */
export const useAgentNetwork = (): Polled<AgentGraphResponse> =>
  usePolled("network", () => api.agents.graph())

/** `GET /api/agents/{id}/tasks`, polled while the Tasks page shows a run. */
export const useTaskGraph = (runId: string | null): Polled<AgentTaskGraph> =>
  usePolled(runId, () => api.agents.tasks(runId as string))
