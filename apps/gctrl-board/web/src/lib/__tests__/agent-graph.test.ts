import { describe, expect, it } from "vitest"
import {
  type AgentGraphEdge,
  filterEdges,
  layoutNetwork,
  layoutTasks,
  statusTone,
} from "../agent-graph"
import type { AgentRun } from "../../types"

const NOW = new Date("2026-06-10T12:00:00Z")
const run = (id: string, project = "api"): AgentRun =>
  ({ id, name: id, title: id, project_key: project, harness: "claude", state: "idle" }) as unknown as AgentRun
const edge = (from: string, to: string, last_at: string, kind = "message"): AgentGraphEdge => ({
  from, to, kind, count: 1, first_at: last_at, last_at, summary: "hi",
})

describe("filterEdges", () => {
  const edges = [edge("a", "b", "2026-06-09T00:00:00Z"), edge("b", "c", "2026-05-01T00:00:00Z")]
  it("keeps only the last 7 days for the week range", () => {
    expect(filterEdges(edges, "week", NOW).map((e) => e.to)).toEqual(["b"])
  })
  it("keeps everything for all time", () => {
    expect(filterEdges(edges, "all", NOW)).toHaveLength(2)
  })
})

describe("layoutNetwork", () => {
  const recent = "2026-06-09T00:00:00Z"
  it("lays each connected component on its own band, with no overlap", () => {
    const l = layoutNetwork(
      {
        runs: ["a", "b", "c", "d"].map((i) => run(i)),
        agents: [],
        edges: [edge("a", "b", recent), edge("c", "d", recent)],
      },
      "week",
      NOW,
    )
    expect(l.components).toBe(2)
    const [a, b, c] = ["a", "b", "c"].map((id) => l.nodes.find((n) => n.id === id))
    expect(b?.x).toBeGreaterThan(a?.x ?? 0)
    expect((c?.y ?? 0) >= (a?.y ?? 0) + (a?.h ?? 0)).toBe(true)
  })
  it("drops nodes only old edges touch, and edges to unknown ids", () => {
    const l = layoutNetwork(
      {
        runs: ["a", "b", "c"].map((i) => run(i)),
        agents: [{ id: "who:x", label: "x" }],
        edges: [edge("a", "who:x", recent, "handoff"), edge("b", "c", "2026-01-01T00:00:00Z"), edge("a", "ghost", recent)],
      },
      "week",
      NOW,
    )
    expect(l.nodes.map((n) => n.id).sort()).toEqual(["a", "who:x"])
    expect(l.edges).toHaveLength(1)
  })
  it("is empty without edges", () => {
    const l = layoutNetwork({ runs: [run("a")], agents: [], edges: [] }, "all", NOW)
    expect(l.nodes).toEqual([])
    expect(l.height).toBe(0)
  })
  it("fans parallel edges between one pair apart", () => {
    const l = layoutNetwork(
      { runs: [run("a"), run("b")], agents: [], edges: [edge("a", "b", recent), edge("a", "b", recent, "handoff")] },
      "all",
      NOW,
    )
    expect(new Set(l.edges.map((e) => e.path)).size).toBe(2)
  })
})

describe("layoutTasks", () => {
  const nodes = [
    { id: "t1", kind: "task", label: "Task" },
    { id: "g", kind: "goal", label: "Goal" },
    { id: "s1", kind: "step", label: "Step", status: "done" },
    { id: "z", kind: "future-kind", label: "Z" },
  ]
  it("orders layers goal before steps before tasks and drops dangling edges", () => {
    const l = layoutTasks({
      nodes,
      edges: [{ from: "g", to: "s1", kind: "step" }, { from: "g", to: "missing", kind: "step" }],
      captures: [],
    })
    const y = (id: string) => l.nodes.find((n) => n.node.id === id)?.y ?? -1
    expect(y("g")).toBeLessThan(y("s1"))
    expect(y("s1")).toBeLessThan(y("t1"))
    expect(l.edges).toHaveLength(1)
    expect(l.nodes.find((n) => n.node.id === "z")).toBeDefined()
  })
  it("grows a node that has captures and keeps unknown sources", () => {
    const l = layoutTasks({
      nodes,
      edges: [],
      captures: [{ id: "p.1", node: "s1", source: "from-a-new-source", label: "shot", media_type: "image/gif" }],
    })
    const withCap = l.nodes.find((n) => n.node.id === "s1")
    const without = l.nodes.find((n) => n.node.id === "t1")
    expect(withCap?.captures[0].source).toBe("from-a-new-source")
    expect(withCap?.h).toBeGreaterThan(without?.h ?? 0)
  })
})

describe("statusTone", () => {
  it("maps known statuses and treats others as neutral", () => {
    expect(statusTone("completed")).toBe("ok")
    expect(statusTone("In_Progress")).toBe("active")
    expect(statusTone("blocked")).toBe("bad")
    expect(statusTone("whatever")).toBe("idle")
    expect(statusTone(null)).toBe("idle")
  })
})
