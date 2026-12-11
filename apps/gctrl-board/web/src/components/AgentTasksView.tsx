import { Camera } from "lucide-react"
import { useMemo, useState } from "react"
import { useTaskGraph } from "../hooks/useAgentGraphs"
import { api } from "../api/client"
import {
  type StatusTone,
  type TaskNodeBox,
  isImage,
  layoutTasks,
  statusTone,
} from "../lib/agent-graph"
import { CaptureViewer } from "./CaptureViewer"

const TONE_CLASS: Record<StatusTone, string> = {
  ok: "border-emerald-500/40 text-emerald-300",
  active: "border-amber-500/40 text-amber-300",
  warn: "border-sky-500/40 text-sky-300",
  bad: "border-rose-500/40 text-rose-300",
  idle: "border-zinc-700 text-zinc-400",
}

const MAX_THUMBS = 3

/**
 * One run's task graph in layers: goal, steps, tasks, sub-agents, peers,
 * hand-offs and GitHub refs, with each node's status and captures.
 * Spec: agent-panel.md § Task graph, § Captures.
 */
export function AgentTasksView({
  runId,
  onSelectRun,
}: {
  runId: string | null
  onSelectRun: (id: string) => void
}) {
  const { data, loading, error } = useTaskGraph(runId)
  const layout = useMemo(() => (data ? layoutTasks(data) : null), [data])
  const [viewing, setViewing] = useState<number | null>(null)
  const captures = data?.captures ?? []

  if (runId === null) {
    return (
      <p className="text-[13px] font-mono text-zinc-600 px-6 py-8" data-testid="agents-tasks-pick">
        Select a run on Network to see its task graph.
      </p>
    )
  }
  if (loading && !data) {
    return (
      <p className="text-[13px] font-mono text-zinc-600 px-6 py-8" data-testid="agents-tasks-loading">
        loading task graph…
      </p>
    )
  }
  if (!layout || !data) {
    return (
      <p className="text-[13px] font-mono text-rose-400 px-6 py-8" data-testid="agents-tasks-error">
        Cannot load tasks for {runId}: {error}
      </p>
    )
  }
  const truncated = data.truncated.tasks + data.truncated.subagents + (data.truncated.captures ?? 0)
  return (
    <div className="flex flex-col flex-1 min-h-0" data-testid="agents-tasks">
      <div className="flex items-center gap-3 px-4 py-2 text-[11px] font-mono border-b border-zinc-800/60 text-zinc-500">
        <span className="text-zinc-300 truncate">{runId}</span>
        {!data.complete && <span>scanning transcript…</span>}
        {truncated > 0 && (
          <span>
            {data.truncated.tasks} tasks, {data.truncated.subagents} sub-agents,{" "}
            {data.truncated.captures ?? 0} captures not shown
          </span>
        )}
        {error && (
          <span className="ml-auto text-rose-400" title={error}>
            kernel unreachable — showing last result
          </span>
        )}
      </div>
      <div className="flex-1 min-h-0 overflow-auto">
        {layout.nodes.length === 0 ? (
          <p className="text-[13px] font-mono text-zinc-600 px-6 py-8" data-testid="agents-tasks-empty">
            This run has no goal, steps or tasks yet.
          </p>
        ) : (
          <div className="relative" style={{ width: layout.width, height: layout.height }}>
            <svg width={layout.width} height={layout.height} className="absolute inset-0" role="img" aria-label="Task graph">
              {layout.edges.map((e) => (
                <path
                  key={e.key}
                  d={e.path}
                  data-testid="agents-tasks-edge"
                  data-kind={e.edge.kind}
                  fill="none"
                  stroke="#52525b"
                  strokeWidth={1.25}
                  strokeDasharray={e.edge.kind === "blocks" ? "4 3" : undefined}
                />
              ))}
              {layout.layers.map((l) => (
                <text key={l.kind} x={24} y={l.y + 12} className="fill-zinc-600 text-[10px] font-mono uppercase">
                  {l.label}
                </text>
              ))}
            </svg>
            {layout.nodes.map((box) => (
              <TaskNodeCard
                key={box.node.id}
                box={box}
                runId={runId}
                onSelectRun={onSelectRun}
                onView={(captureId) => {
                  const i = captures.findIndex((c) => c.id === captureId)
                  if (i >= 0) setViewing(i)
                }}
              />
            ))}
          </div>
        )}
      </div>
      {viewing !== null && (
        <CaptureViewer
          runId={runId}
          captures={captures}
          index={viewing}
          onIndex={setViewing}
          onClose={() => setViewing(null)}
        />
      )}
    </div>
  )
}

function TaskNodeCard({
  box,
  runId,
  onSelectRun,
  onView,
}: {
  box: TaskNodeBox
  runId: string
  onSelectRun: (id: string) => void
  onView: (captureId: string) => void
}) {
  const { node, captures } = box
  const tone = statusTone(node.status)
  const peer = node.kind === "peer" && node.run ? node.run : null
  return (
    <div
      data-testid="agents-task-node"
      data-kind={node.kind}
      className="absolute bg-zinc-900 border border-zinc-700 px-2 py-1 overflow-hidden"
      style={{ left: box.x, top: box.y, width: box.w, height: box.h }}
      title={node.detail ?? node.label}
    >
      <div className="flex items-center gap-1.5">
        {captures.length > 0 && (
          <Camera size={12} className="text-sky-300 shrink-0" aria-label="has captures" data-testid="task-node-camera" />
        )}
        {peer ? (
          <button
            type="button"
            onClick={() => onSelectRun(peer)}
            className="text-[12px] font-display font-semibold text-emerald-300 truncate text-left cursor-pointer hover:underline"
          >
            {node.label}
          </button>
        ) : node.url ? (
          <a
            href={node.url}
            target="_blank"
            rel="noreferrer noopener"
            className="text-[12px] font-display font-semibold text-emerald-300 truncate hover:underline"
          >
            {node.label}
          </a>
        ) : (
          <span className="text-[12px] font-display font-semibold text-zinc-200 truncate">{node.label}</span>
        )}
      </div>
      <div className="flex items-center gap-1.5 mt-0.5 text-[10px] font-mono">
        <span className="text-zinc-500">{node.kind}</span>
        {node.status && (
          <span className={`px-1 border ${TONE_CLASS[tone]}`} data-testid="task-node-status">
            {node.status}
          </span>
        )}
      </div>
      {captures.length > 0 && (
        <div className="flex gap-1 mt-1" data-testid="task-node-strip">
          {captures.slice(0, MAX_THUMBS).map((c) =>
            isImage(c.media_type) ? (
              <button
                key={c.id}
                type="button"
                onClick={() => onView(c.id)}
                title={c.caption ?? c.label}
                className="h-8 w-12 bg-zinc-950 border border-zinc-800 hover:border-sky-400/60 cursor-pointer overflow-hidden"
              >
                <img
                  src={api.agents.captureUrl(runId, c.id)}
                  alt={c.label}
                  loading="lazy"
                  className="h-full w-full object-cover"
                />
              </button>
            ) : (
              <button
                key={c.id}
                type="button"
                onClick={() => onView(c.id)}
                className="h-8 px-1 text-[10px] font-mono text-zinc-400 border border-zinc-800 cursor-pointer"
              >
                {c.label}
              </button>
            ),
          )}
          {captures.length > MAX_THUMBS && (
            <span className="self-center text-[10px] font-mono text-zinc-500">
              +{captures.length - MAX_THUMBS}
            </span>
          )}
        </div>
      )}
    </div>
  )
}
