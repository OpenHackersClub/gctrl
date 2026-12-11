import { useMemo, useState } from "react"
import { useAgentNetwork } from "../hooks/useAgentGraphs"
import { type NetRange, NET_RANGES, isScanning, layoutNetwork } from "../lib/agent-graph"

const KIND_STROKE: Record<string, string> = { message: "#38bdf8", handoff: "#f59e0b" }

/**
 * Runs as nodes and the messages and hand-offs between them as edges, each
 * connected component on its own band. Selecting a run opens its task graph.
 * Spec: agent-panel.md § Agent network.
 */
export function AgentNetworkView({ onSelectRun }: { onSelectRun: (id: string) => void }) {
  const { data, loading, error } = useAgentNetwork()
  const [range, setRange] = useState<NetRange>("week")
  const layout = useMemo(
    () => (data ? layoutNetwork(data, range, new Date()) : null),
    [data, range],
  )

  return (
    <div className="flex flex-col flex-1 min-h-0" data-testid="agents-network">
      <div className="flex items-center gap-2 px-4 py-2 text-[11px] font-mono border-b border-zinc-800/60">
        {NET_RANGES.map((r) => (
          <button
            key={r.key}
            type="button"
            data-testid={`agents-range-${r.key}`}
            aria-pressed={range === r.key}
            onClick={() => setRange(r.key)}
            className={`px-2 py-1 border cursor-pointer ${
              range === r.key
                ? "border-emerald-500/50 text-emerald-300"
                : "border-zinc-800 text-zinc-400 hover:text-zinc-200"
            }`}
          >
            {r.label}
          </button>
        ))}
        <span className="ml-auto text-zinc-500">
          {layout && layout.nodes.length > 0 &&
            `${layout.nodes.length} nodes · ${layout.edges.length} links${
              data && data.unresolved > 0 ? ` · ${data.unresolved} unmatched` : ""
            }`}
        </span>
        {error && (
          <span className="text-rose-400" title={error}>
            kernel unreachable{data ? " — showing last result" : ""}
          </span>
        )}
      </div>
      <div className="flex-1 min-h-0 overflow-auto">
        {loading && !data ? (
          <p className="text-[13px] font-mono text-zinc-600 px-6 py-8" data-testid="agents-network-loading">
            loading network…
          </p>
        ) : !layout ? (
          <p className="text-[13px] font-mono text-rose-400 px-6 py-8" data-testid="agents-network-error">
            Cannot reach /api/agents/graph: {error}
          </p>
        ) : layout.nodes.length === 0 ? (
          <p className="text-[13px] font-mono text-zinc-600 px-6 py-8" data-testid="agents-network-empty">
            {isScanning(data)
              ? "Scanning transcripts for messages and hand-offs…"
              : range === "week"
                ? "No messages or hand-offs between runs in the last 7 days."
                : "No messages or hand-offs between runs yet."}
          </p>
        ) : (
          <div className="relative" style={{ width: layout.width, height: layout.height }}>
            <svg
              width={layout.width}
              height={layout.height}
              className="absolute inset-0"
              role="img"
              aria-label="Agent network"
            >
              <defs>
                {Object.entries(KIND_STROKE).map(([kind, color]) => (
                  <marker
                    key={kind}
                    id={`net-arrow-${kind}`}
                    viewBox="0 0 8 8"
                    refX="7"
                    refY="4"
                    markerWidth="7"
                    markerHeight="7"
                    orient="auto"
                  >
                    <path d="M0,0 L8,4 L0,8 z" fill={color} />
                  </marker>
                ))}
              </defs>
              {layout.edges.map((e) => (
                <g key={e.key} data-testid="agents-network-edge" data-kind={e.edge.kind}>
                  <title>{`${e.edge.kind} ×${e.edge.count}: ${e.edge.summary}`}</title>
                  <path
                    d={e.path}
                    fill="none"
                    stroke={KIND_STROKE[e.edge.kind] ?? "#71717a"}
                    strokeWidth={Math.min(1 + Math.log2(e.edge.count), 4)}
                    strokeDasharray={e.edge.kind === "handoff" ? "5 3" : undefined}
                    markerEnd={`url(#net-arrow-${e.edge.kind in KIND_STROKE ? e.edge.kind : "message"})`}
                  />
                  {e.edge.count > 1 && (
                    <text x={e.lx} y={e.ly - 4} textAnchor="middle" className="fill-zinc-400 text-[10px] font-mono">
                      ×{e.edge.count}
                    </text>
                  )}
                </g>
              ))}
            </svg>
            {layout.nodes.map((n) =>
              n.run ? (
                <button
                  key={n.id}
                  type="button"
                  data-testid="agents-network-node"
                  data-run={n.id}
                  onClick={() => onSelectRun(n.id)}
                  title={`Open ${n.label}'s task graph`}
                  className="absolute text-left px-2 py-1 bg-zinc-900 border border-zinc-700 hover:border-emerald-500/60 cursor-pointer overflow-hidden"
                  style={{ left: n.x, top: n.y, width: n.w, height: n.h }}
                >
                  <span className="block text-[12px] font-display font-semibold text-zinc-200 truncate">
                    {n.label}
                  </span>
                  <span className="block text-[10px] font-mono text-zinc-500 truncate">
                    {n.run.project_key} · {n.run.harness} · {n.run.state}
                  </span>
                </button>
              ) : (
                <div
                  key={n.id}
                  data-testid="agents-network-agent"
                  className="absolute px-2 flex items-center bg-zinc-950 border border-dashed border-zinc-700 text-[11px] font-mono text-zinc-400 truncate"
                  style={{ left: n.x, top: n.y, width: n.w, height: n.h }}
                >
                  {n.label}
                </div>
              ),
            )}
          </div>
        )}
      </div>
    </div>
  )
}
