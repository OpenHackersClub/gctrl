// Load the fixture named in ?fixture=, render lanes × state columns of cards,
// then signal readiness two animation frames later (after the first paint).
const STATES = ["needs_you", "running", "idle", "resumable", "done"]

function render(runs) {
  const byProject = new Map()
  for (const r of runs) {
    if (!byProject.has(r.project_key)) byProject.set(r.project_key, [])
    byProject.get(r.project_key).push(r)
  }
  const root = document.getElementById("root")
  for (const [key, list] of [...byProject].sort()) {
    const lane = document.createElement("div")
    lane.className = "lane"
    const label = document.createElement("div")
    label.className = "key"
    label.textContent = `${key} (${list.length})`
    lane.append(label)
    for (const state of STATES) {
      const col = document.createElement("div")
      col.className = "col"
      for (const r of list.filter((x) => x.state === state)) {
        const card = document.createElement("div")
        card.className = `card ${r.state}`
        const title = document.createElement("div")
        title.className = "title"
        title.textContent = r.title
        const meta = document.createElement("div")
        meta.className = "meta"
        const badge = document.createElement("span")
        badge.className = "badge"
        badge.textContent = r.harness
        meta.append(badge, `${r.tokens.toLocaleString()} tok · ${r.cwd}`)
        card.append(title, meta)
        col.append(card)
      }
      lane.append(col)
    }
    root.append(lane)
  }
}

// With ?updates=K, replace the board K times, 250 ms apart, after the first
// paint (a full re-render, as a poll result does), and report each update's
// time from data change to the frame after it paints.
const params = new URLSearchParams(location.search)
const UPDATES = Number(params.get("updates") || 0)

const afterPaint = (fn) => requestAnimationFrame(() => requestAnimationFrame(fn))

function runUpdates(base) {
  const samples = []
  let i = 0
  const tick = () => {
    if (i === UPDATES) {
      console.log(`gctrl-bench:updates ${JSON.stringify(samples)}`)
      return
    }
    i += 1
    const next = base.map((r) => ({ ...r, title: `#${i} ${r.title}` }))
    const t0 = performance.now()
    document.getElementById("root").replaceChildren()
    render(next)
    afterPaint(() => {
      samples.push(performance.now() - t0)
      setTimeout(tick, 250)
    })
  }
  setTimeout(tick, 250)
}

const script = document.createElement("script")
script.src = `file://${params.get("fixture")}`
script.onload = () => {
  render(window.FIXTURE)
  afterPaint(() => {
    console.log("gctrl-bench:ready")
    if (UPDATES > 0) runUpdates(window.FIXTURE)
  })
}
document.head.append(script)
