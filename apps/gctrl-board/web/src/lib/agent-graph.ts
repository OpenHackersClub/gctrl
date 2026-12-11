import type { AgentRun } from "../types"

/**
 * Response shapes and layout of the agent network and task graph. Spec:
 * vault/specs/architecture/apps/agent-panel.md § Agent network, § Task graph,
 * § Captures. The layout is pure so the views stay thin.
 */

export interface AgentGraphEdge {
  /** A run id. */
  from: string
  /** A run id, or `who:<name>` for an agent that names no run. */
  to: string
  /** `message` or `handoff`; other kinds draw as plain links. */
  kind: string
  count: number
  first_at: string
  last_at: string
  summary: string
}

export interface AgentGraphAgent {
  id: string
  label: string
}

export interface AgentGraphResponse {
  generated_at: string
  /** False while the first transcript scan runs. */
  complete: boolean
  runs: AgentRun[]
  agents: AgentGraphAgent[]
  edges: AgentGraphEdge[]
  unresolved: number
}

export interface TaskNode {
  id: string
  /** `goal`, `step`, `task`, `subagent`, `peer`, `handoff` or `ref`; open set. */
  kind: string
  label: string
  status?: string | null
  detail?: string | null
  at?: string | null
  done_at?: string | null
  /** The run a `peer` node stands for. */
  run?: string | null
  url?: string | null
}

export interface TaskEdge {
  from: string
  to: string
  kind: string
}

export interface TaskCapture {
  id: string
  node: string
  /** Open set of strings: `transcript`, `posted`, and whatever later sources add. */
  source: string
  label: string
  caption?: string | null
  media_type: string
  at?: string | null
}

export interface AgentTaskGraph {
  id: string
  complete: boolean
  nodes: TaskNode[]
  edges: TaskEdge[]
  /** Newest first. */
  captures?: TaskCapture[]
  truncated: { tasks: number; subagents: number; captures?: number }
}

export type NetRange = "week" | "all"

export const NET_RANGES: readonly { key: NetRange; label: string }[] = [
  { key: "week", label: "Last 7 days" },
  { key: "all", label: "All time" },
]

const WEEK_MS = 7 * 24 * 3_600_000

/** Whether a network request settled with the first transcript scan unfinished. */
export const isScanning = (g: { complete: boolean } | null): boolean => g !== null && !g.complete

export interface NetNodeBox {
  id: string
  /** A run, or an agent that names no run. */
  run: AgentRun | null
  label: string
  x: number
  y: number
  w: number
  h: number
}

export interface NetEdgeLine {
  key: string
  edge: AgentGraphEdge
  /** SVG path between the two boxes. */
  path: string
  /** Where the count label sits. */
  lx: number
  ly: number
}

export interface NetworkLayout {
  nodes: NetNodeBox[]
  edges: NetEdgeLine[]
  width: number
  height: number
  /** Connected components laid out, each on its own band. */
  components: number
}

export const RUN_BOX = { w: 208, h: 56 } as const
export const AGENT_BOX = { w: 128, h: 32 } as const
const GAP_X = 96
const GAP_Y = 24
const BAND_GAP = 56
const PAD = 24

const parseTime = (iso: string): number | null => {
  const t = Date.parse(iso)
  return Number.isNaN(t) ? null : t
}

/** Edges whose newest message falls in the range; an unparseable time stays. */
export function filterEdges(
  edges: readonly AgentGraphEdge[],
  range: NetRange,
  now: Date,
): AgentGraphEdge[] {
  if (range === "all") return [...edges]
  const cutoff = now.getTime() - WEEK_MS
  return edges.filter((e) => {
    const t = parseTime(e.last_at)
    return t === null || t >= cutoff
  })
}

/**
 * Lay the network out: each connected component takes its own horizontal band,
 * with its best-connected node in the first column and every other node in
 * the column of its distance from it. A node stays only while an edge touches it.
 */
export function layoutNetwork(
  resp: Pick<AgentGraphResponse, "runs" | "agents" | "edges">,
  range: NetRange,
  now: Date,
): NetworkLayout {
  const runs = new Map(resp.runs.map((r) => [r.id, r]))
  const agents = new Map(resp.agents.map((a) => [a.id, a.label]))
  const known = (id: string) => runs.has(id) || agents.has(id)
  const edges = filterEdges(resp.edges, range, now).filter((e) => known(e.from) && known(e.to))

  const adj = new Map<string, Set<string>>()
  const link = (a: string, b: string) => {
    if (!adj.has(a)) adj.set(a, new Set())
    adj.get(a)?.add(b)
  }
  for (const e of edges) {
    link(e.from, e.to)
    link(e.to, e.from)
  }
  // Stable order: runs by project then id, then agents by id.
  const order = (a: string, b: string) => {
    const ra = runs.get(a)
    const rb = runs.get(b)
    if (ra && rb) return ra.project_key.localeCompare(rb.project_key) || a.localeCompare(b)
    if (ra) return -1
    if (rb) return 1
    return a.localeCompare(b)
  }
  const ids = [...adj.keys()].sort(order)

  const seen = new Set<string>()
  const boxes = new Map<string, NetNodeBox>()
  let top = PAD
  let width = 0
  let components = 0
  for (const start of ids) {
    if (seen.has(start)) continue
    const members: string[] = []
    const stack = [start]
    seen.add(start)
    while (stack.length > 0) {
      const id = stack.pop() as string
      members.push(id)
      for (const n of adj.get(id) ?? []) {
        if (!seen.has(n)) {
          seen.add(n)
          stack.push(n)
        }
      }
    }
    members.sort(order)
    const root = members.reduce((best, id) =>
      (adj.get(id)?.size ?? 0) > (adj.get(best)?.size ?? 0) ? id : best,
    )
    const layer = new Map<string, number>([[root, 0]])
    const queue = [root]
    while (queue.length > 0) {
      const id = queue.shift() as string
      for (const n of [...(adj.get(id) ?? [])].sort(order)) {
        if (!layer.has(n)) {
          layer.set(n, (layer.get(id) ?? 0) + 1)
          queue.push(n)
        }
      }
    }
    const columns: string[][] = []
    for (const id of members) {
      const l = layer.get(id) ?? 0
      if (!columns[l]) columns[l] = []
      columns[l].push(id)
    }
    let bandHeight = 0
    let x = PAD
    for (const col of columns) {
      if (!col) continue
      const colW = Math.max(...col.map((id) => (runs.has(id) ? RUN_BOX.w : AGENT_BOX.w)))
      let y = top
      for (const id of col) {
        const run = runs.get(id) ?? null
        const size = run ? RUN_BOX : AGENT_BOX
        boxes.set(id, {
          id,
          run,
          label: run ? run.name ?? run.title : agents.get(id) ?? id,
          x,
          y,
          ...size,
        })
        y += size.h + GAP_Y
      }
      bandHeight = Math.max(bandHeight, y - top - GAP_Y)
      x += colW + GAP_X
    }
    width = Math.max(width, x - GAP_X + PAD)
    top += bandHeight + BAND_GAP
    components += 1
  }

  const lines: NetEdgeLine[] = []
  const parallel = new Map<string, number>()
  for (const e of edges) {
    const a = boxes.get(e.from)
    const b = boxes.get(e.to)
    if (!a || !b) continue
    const pair = [e.from, e.to].sort().join("|")
    const k = parallel.get(pair) ?? 0
    parallel.set(pair, k + 1)
    lines.push({ key: `${e.from}>${e.to}:${e.kind}`, edge: e, ...edgePath(a, b, k) })
  }
  return {
    nodes: [...boxes.values()],
    edges: lines,
    width,
    height: Math.max(top - BAND_GAP + PAD, 0),
    components,
  }
}

type Box = { x: number; y: number; w: number; h: number }

/** A curve from the facing sides of two boxes; `k` fans parallel edges apart. */
function edgePath(a: Box, b: Box, k: number): { path: string; lx: number; ly: number } {
  const fan = k === 0 ? 0 : (k % 2 === 1 ? 1 : -1) * Math.ceil(k / 2) * 18
  const ac = { x: a.x + a.w / 2, y: a.y + a.h / 2 }
  const bc = { x: b.x + b.w / 2, y: b.y + b.h / 2 }
  const horizontal = Math.abs(bc.x - ac.x) >= Math.abs(bc.y - ac.y)
  let sx: number
  let sy: number
  let ex: number
  let ey: number
  if (horizontal) {
    const right = bc.x >= ac.x
    sx = right ? a.x + a.w : a.x
    ex = right ? b.x : b.x + b.w
    sy = ac.y + fan
    ey = bc.y + fan
    const mx = (sx + ex) / 2
    return { path: `M${sx},${sy} C${mx},${sy} ${mx},${ey} ${ex},${ey}`, lx: mx, ly: (sy + ey) / 2 }
  }
  const down = bc.y >= ac.y
  sy = down ? a.y + a.h : a.y
  ey = down ? b.y : b.y + b.h
  sx = ac.x + fan
  ex = bc.x + fan
  const my = (sy + ey) / 2
  return { path: `M${sx},${sy} C${sx},${my} ${ex},${my} ${ex},${ey}`, lx: (sx + ex) / 2, ly: my }
}

/** Task graph layers, top to bottom. An unknown kind lands in the last layer. */
export const TASK_LAYERS = ["goal", "step", "task", "subagent", "peer", "handoff", "ref"] as const

export const TASK_LAYER_LABELS: Record<string, string> = {
  goal: "Goal",
  step: "Steps",
  task: "Tasks",
  subagent: "Sub-agents",
  peer: "Peers",
  handoff: "Hand-offs",
  ref: "GitHub",
}

export interface TaskNodeBox {
  node: TaskNode
  x: number
  y: number
  w: number
  h: number
  captures: TaskCapture[]
}

export interface TaskEdgeLine {
  key: string
  edge: TaskEdge
  path: string
}

export interface TaskLayout {
  nodes: TaskNodeBox[]
  edges: TaskEdgeLine[]
  /** The layers present, with the y of each one's first row. */
  layers: { kind: string; label: string; y: number }[]
  width: number
  height: number
}

export const TASK_BOX = { w: 208, h: 58 } as const
/** Height added to a node that carries captures, for the thumbnail strip. */
export const STRIP_H = 44
const PER_ROW = 5
const TGAP_X = 20
const TGAP_Y = 36
const LABEL_H = 22

/** Group captures by the node they belong to, newest first as the kernel sends them. */
export function capturesByNode(captures: readonly TaskCapture[] | undefined): Map<string, TaskCapture[]> {
  const out = new Map<string, TaskCapture[]>()
  for (const c of captures ?? []) {
    const list = out.get(c.node)
    if (list) list.push(c)
    else out.set(c.node, [c])
  }
  return out
}

export function layoutTasks(graph: Pick<AgentTaskGraph, "nodes" | "edges" | "captures">): TaskLayout {
  const caps = capturesByNode(graph.captures)
  const byLayer = new Map<string, TaskNode[]>()
  for (const n of graph.nodes) {
    const key = (TASK_LAYERS as readonly string[]).includes(n.kind) ? n.kind : "ref"
    const list = byLayer.get(key)
    if (list) list.push(n)
    else byLayer.set(key, [n])
  }
  const boxes = new Map<string, TaskNodeBox>()
  const layers: TaskLayout["layers"] = []
  let y = PAD
  let width = 0
  for (const kind of TASK_LAYERS) {
    const nodes = byLayer.get(kind)
    if (!nodes) continue
    layers.push({ kind, label: TASK_LAYER_LABELS[kind] ?? kind, y })
    y += LABEL_H
    for (let i = 0; i < nodes.length; i += PER_ROW) {
      const row = nodes.slice(i, i + PER_ROW)
      const rowH = Math.max(
        ...row.map((n) => TASK_BOX.h + ((caps.get(n.id)?.length ?? 0) > 0 ? STRIP_H : 0)),
      )
      row.forEach((node, j) => {
        const captures = caps.get(node.id) ?? []
        boxes.set(node.id, {
          node,
          x: PAD + j * (TASK_BOX.w + TGAP_X),
          y,
          w: TASK_BOX.w,
          h: TASK_BOX.h + (captures.length > 0 ? STRIP_H : 0),
          captures,
        })
      })
      width = Math.max(width, PAD * 2 + row.length * TASK_BOX.w + (row.length - 1) * TGAP_X)
      y += rowH + TGAP_Y
    }
  }
  const lines: TaskEdgeLine[] = []
  for (const e of graph.edges) {
    const a = boxes.get(e.from)
    const b = boxes.get(e.to)
    if (!a || !b) continue
    lines.push({ key: `${e.from}>${e.to}:${e.kind}`, edge: e, path: taskEdgePath(a, b) })
  }
  return { nodes: [...boxes.values()], edges: lines, layers, width, height: Math.max(y - TGAP_Y + PAD, 0) }
}

function taskEdgePath(a: Box, b: Box): string {
  if (b.y >= a.y + a.h) {
    const sx = a.x + a.w / 2
    const sy = a.y + a.h
    const ex = b.x + b.w / 2
    const ey = b.y
    const my = (sy + ey) / 2
    return `M${sx},${sy} C${sx},${my} ${ex},${my} ${ex},${ey}`
  }
  if (a.y >= b.y + b.h) return taskEdgePath(b, a)
  // Same row: arc over the top between the two boxes.
  const left = a.x <= b.x ? a : b
  const right = left === a ? b : a
  const sx = left.x + left.w
  const ex = right.x
  const y = Math.min(a.y, b.y) + TASK_BOX.h / 2
  const mx = (sx + ex) / 2
  return `M${sx},${y} Q${mx},${y - 18} ${ex},${y}`
}

/** Tone of a node status; unknown statuses read as neutral. */
export type StatusTone = "ok" | "active" | "warn" | "bad" | "idle"

export function statusTone(status: string | null | undefined): StatusTone {
  switch ((status ?? "").toLowerCase()) {
    case "done":
    case "completed":
    case "complete":
    case "merged":
    case "answered":
      return "ok"
    case "in_progress":
    case "running":
    case "active":
    case "open":
    case "working":
      return "active"
    case "blocked":
    case "failed":
    case "error":
    case "closed":
    case "cancelled":
      return "bad"
    case "waiting":
    case "pending":
    case "draft":
      return "warn"
    default:
      return "idle"
  }
}

export const isImage = (mediaType: string): boolean => mediaType.toLowerCase().startsWith("image/")
