# GroundCtrl — Roadmap

> Milestones and task breakdown for gctrl. See [PRD.md](PRD.md) for the problem, goals, and design principles.

## M1: Kernel Core — Shipped

| Feature | Description | Status |
|---------|-------------|--------|
| Telemetry | OTel receiver, session tracking, cost attribution | Shipped (123 tests) |
| Storage | DuckDB embedded, 12 tables, schema migrations | Shipped |
| Guardrails | Policy engine: budgets, loops, commands, branches | Shipped |
| Context Manager | DuckDB + filesystem store, CLI, HTTP API | Shipped |
| Net Utilities | Fetch, crawl, compact, import | Shipped |
| Analytics | Cost, latency, scores, daily trends, trace trees | Shipped |

## M2: Orchestration & Board — In Progress

**Goal:** Agents autonomously pick up issues, execute work, and report results via the board.

### M2a: gctrl-board Core (Effect-TS)

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Board DuckDB adapter | Effect-TS adapter that writes to `board_*` tables via HTTP API | P0 | M1 | TBD |
| Issue CRUD service | `BoardService.createIssue`, `moveIssue`, `listIssues`, `getIssue` | P0 | Board DuckDB adapter | TBD |
| Issue status lifecycle | Enforce kanban transitions (backlog→todo→in_progress→in_review→done) with side-effect validation | P0 | Issue CRUD | TBD |
| Dependency resolver | `DependencyResolver` service — add/remove edges, cycle detection, auto-unblock | P1 | Issue CRUD | TBD |
| Board CLI bridge | Rust CLI delegates `gctrl board *` to Effect-TS service via HTTP | P0 | Issue CRUD | TBD |
| Board HTTP routes | `/api/board/issues`, `/api/board/projects` mounted on Rust daemon | P0 | Board CLI bridge | TBD |

### M2b: Scheduler & Orchestrator (Rust)

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Task table + CRUD | Implement `tasks` table in DuckDB, `SchedulerPort` trait methods | P0 | M1 | TBD |
| User/persona table | Implement `users` table, `UserKind`, capability grants | P0 | M1 | TBD |
| Scheduler tokio adapter | In-process timer adapter for `schedule_once`/`schedule_recurring` | P1 | Task CRUD | TBD |
| Orchestrator claim machine | Implement Unclaimed→Claimed→Running→Released state machine in Rust | P0 | Task CRUD | TBD |
| Dispatch eligibility | 7-condition check: task exists, not terminal, not claimed, slots available, deps met, user resolvable | P0 | Claim machine, User table | TBD |
| Agent adapter (Claude Code) | Spawn `claude` CLI with rendered prompt, capture exit code | P0 | Dispatch eligibility | TBD |
| Retry with backoff | Exponential backoff on failure, continuation check on success | P1 | Agent adapter | TBD |
| Reconciliation loop | Detect stalled sessions, validate scheduler state, propagate terminal status | P1 | Claim machine | TBD |
| `gctrl orchestrate` CLI | `dispatch`, `list`, `pause`, `resume`, `status` subcommands | P0 | Claim machine | TBD |

### M2c: Board ↔ Kernel Integration

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Session→Issue linking | Auto-link session to issue when span references issue key | P1 | M2a Issue CRUD, M1 Telemetry | TBD |
| Cost accumulation | Roll up session cost/tokens to linked issue | P1 | Session→Issue linking | TBD |
| Auto-transitions | Issue moves to `in_progress` on first session, `in_review` on PR open | P1 | Session→Issue linking | TBD |
| Agent assignment | `gctrl board assign BACK-42 --agent claude-code` → creates task, dispatches | P1 | M2b Orchestrator, M2a Board | TBD |

**Done when:** `gctrl board assign BACK-42 --agent claude-code` creates a task, the orchestrator dispatches a Claude Code session, telemetry links back to the issue, and cost accumulates.

## M3: Sync & Team — Planned

**Goal:** Multiple developers share telemetry and context across devices.

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Parquet export | `COPY ... TO ... FORMAT PARQUET` for sessions, spans, traffic tables | P0 | M1 Storage | TBD |
| R2 upload adapter | S3-compatible PUT to Cloudflare R2, device-partitioned paths | P0 | Parquet export | TBD |
| `gctrl sync push` | CLI command to push unsynced rows, mark `synced=true` | P0 | R2 upload | TBD |
| `gctrl sync pull` | Download remote Parquet into local DuckDB | P1 | R2 upload | TBD |
| `gctrl sync status` | Show sync state — pending rows, last push, R2 bucket | P0 | Parquet export | TBD |
| Context push/pull | Push `~/.local/share/gctrl/context/` to R2 `knowledge/context/`, pull to local | P1 | M1 Context Manager, R2 upload | TBD |
| Knowledge crawl sync | Push `spider/` crawled content to R2 `knowledge/crawls/` | P2 | M1 Net, R2 upload | TBD |
| driver-github | Bidirectional issue sync with GitHub Issues via `TrackerPort` | P1 | M2a Board | TBD |
| driver-linear | Bidirectional issue sync with Linear via `TrackerPort` | P2 | M2a Board | TBD |

**Done when:** `gctrl sync push && gctrl sync pull` on a second device shows the first device's sessions and context.

## M4: Eval, Capacity & Intelligence — Planned

**Goal:** Apps can author and run evals across the full product-dev lifecycle (dev → CI → staging → prod) on a single set of primitives. Agents understand their own performance; teams can forecast delivery.

Observe & Eval owns both the **substrate** (metrics, prompts, judges, datasets, runs, score store) and the **harness** (`gctrl eval run`). See [Observe & Eval architecture](../architecture/apps/observe-eval.md) for the full design.

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Eval primitives schema | `eval_metrics`, `eval_datasets`, `eval_cases`, `eval_runs` tables; extend `scores.target_type` for `eval_case`/`eval_run` and add `scores.eval_run_id` FK. See [implementation/kernel/eval-storage.md](../implementation/kernel/eval-storage.md) | P1 | M1 Storage | TBD |
| Substrate API | `POST /api/eval/score`, `/metrics`, `/datasets`, `/cases`, `/runs` — applications call directly from their own loops | P1 | Eval primitives schema | TBD |
| Built-in judge metrics | Curated set: `faithfulness`, `tool_correctness`, `json_correctness`, `hallucination`, generic `g_eval` | P1 | Substrate API, M1 Model router | TBD |
| Harness runner | `gctrl eval run <suite>` end-to-end runner; thin client of the substrate API | P1 | Substrate API | TBD |
| Baseline & CI gating | `--baseline <run-id>` regression diff, non-zero exit on threshold breach | P1 | Harness runner | TBD |
| Prompt A/B comparison | Compare prompt versions / models against the same suite by score distributions | P2 | Harness runner, M1 Prompt versions | TBD |
| `EvalRunCompleted` event + board surface | Surface regressions on Issue cards in gctrl-board | P2 | Harness runner | TBD |
| TypeScript SDK | Thin wrapper over substrate API for embedded eval in TS apps | P2 | Substrate API | TBD |
| Throughput metrics | Issues closed/week, avg cost/issue, avg duration/issue by agent | P1 | M2c Cost accumulation | TBD |
| Delivery forecast | Given open issues + throughput, estimate completion date | P2 | Throughput metrics | TBD |
| NL→SQL query interface | Natural language → guardrailed SQL for agent self-inspection | P2 | M1 Query engine | TBD |
| Board snapshots | `gctrl board snapshot` → markdown context entry for agent consumption | P1 | M2a Board, M1 Context Manager | TBD |

**Done when:** An app can call `POST /api/eval/score` with `{ metric: "faithfulness", input, output }` from its own dev loop, *and* `gctrl eval run <suite> --baseline <run-id>` exits non-zero on regression in CI — both writing to the same `scores` table queryable as one trend. An agent can run `gctrl query "my cost this session"` and get an answer. A team lead can run `gctrl capacity forecast --milestone v2` and get a date estimate.

## Platform Drivers (driver-macos) — In Progress

**Goal:** Absorb the single-purpose macOS menu-bar utilities into kernel capabilities behind `/api/macos/*`.

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| URL routing (system-wide link router) | gctrl-desktop as default browser; kernel rewrites + routes every out-of-browser link to an explicit browser/profile/app target. Spec: [url-routing.md](../architecture/kernel/url-routing.md) | P1 | driver-macos `PlatformPort` | [#228](https://github.com/OpenHackersClub/gctrl/issues/228) |

## Agent Panel — In Progress

**Goal:** One kanban board of every coding-agent run on the machine (Claude Code, Codex, Hermes Agent, Pi), grouped by project, where a click focuses the live pane or resumes the run in iTerm2, and selected runs gather into one window on a Space. Spec: [agent-panel.md](../architecture/apps/agent-panel.md).

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Harness scan | `gctrl-driver-agents` reads Claude Code transcripts and live registry plus Codex `threads`; `GET /api/agents` with headless and stale filters | P0 | — | [#237](https://github.com/OpenHackersClub/gctrl/issues/237) |
| Board page | `/agents` kanban: state columns × project swimlanes, Needs you from inbox | P0 | Harness scan | [#238](https://github.com/OpenHackersClub/gctrl/issues/238) |
| Open | `POST /api/agents/{id}/open`: focus by tty, or resume in a new iTerm2 tab | P0 | Board page | [#239](https://github.com/OpenHackersClub/gctrl/issues/239) |
| Lifecycle hooks | One hook script for both harnesses, installer, `sessions` mirroring | P1 | Harness scan | [#240](https://github.com/OpenHackersClub/gctrl/issues/240) |
| Done overlay | Drag to Done, archived threads, merged PRs | P1 | Board page | [#241](https://github.com/OpenHackersClub/gctrl/issues/241) |
| Harness adapters | `Adapter` contract; Hermes Agent and Pi adapters; per-harness busy detection | P0 | Harness scan | [#244](https://github.com/OpenHackersClub/gctrl/issues/244) |
| Gather into a Space | Select runs, switch Space by Mission Control shortcut, resume them as tabs of one iTerm2 window; mid-turn runs move when the turn ends | P1 | Open | [#245](https://github.com/OpenHackersClub/gctrl/issues/245) |
| Goal and progress | Cards lead with the goal and current step (Claude session map and `/goal`, Codex thread name); blocked or handoff runs go to Needs you | P1 | Board page | [#246](https://github.com/OpenHackersClub/gctrl/issues/246) |
| Resume all | Per-lane action that reopens every Resumable run | P2 | Open | [#242](https://github.com/OpenHackersClub/gctrl/issues/242) |
| Start a run | `/agents/new`: pick a project and Claude Code or Codex, type a prompt; `POST /api/agents` runs it in a new iTerm2 window on the active Space | P1 | Open | [#260](https://github.com/OpenHackersClub/gctrl/issues/260) |
| Session search | Desktop board: typing, ⌘K or ⌘F searches every run, stale and headless included, ranked by where the words match | P1 | Board page | [#272](https://github.com/OpenHackersClub/gctrl/issues/272) |
| Agent network and task graphs | `GET /api/agents/graph` and `GET /api/agents/{id}/tasks`; desktop Network and Tasks pages | P1 | Board page | [#273](https://github.com/OpenHackersClub/gctrl/issues/273) |
| Captures on the task graph | Transcript images and posted files on task-graph nodes; thumbnail strip and viewer | P1 | Agent network and task graphs | [#274](https://github.com/OpenHackersClub/gctrl/issues/274) |
| Kanban and list | Desktop board switches to a list with column tabs and sortable headers | P2 | Board page | [#275](https://github.com/OpenHackersClub/gctrl/issues/275) |
| Antigravity runs | Board lists Antigravity CLI conversations with liveness, sub-agents and resume | P1 | Board page | [#282](https://github.com/OpenHackersClub/gctrl/issues/282) |

**Done when:** after a reboot, the `/agents` page lists every non-stale interactive run by project, and one click reopens a run in iTerm2 in its original directory.

## Desktop on GPUI — Shipped

**Goal:** Replace the Electron desktop app with a native GPUI app at parity on every desktop view except the deprecated inbox, in one process. Specs: [gctrl-desktop-gpui.md](../architecture/apps/gctrl-desktop-gpui.md), [desktop-gpui.md](../implementation/apps/desktop-gpui.md); decision: [adr-desktop-gpui.md](../architecture/apps/adr-desktop-gpui.md).

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Foundation | `apps/gctrl-desktop/native/` crate, `KernelClient`, routes, sidecar supervisor, status item under GPUI's run loop | P0 | — | [#250](https://github.com/OpenHackersClub/gctrl/issues/250) |
| Native shell parity | Prevent-sleep status menu, `gctrl://` allowlist, Login Item, vault choice, menus, activation policy | P0 | Foundation | [#251](https://github.com/OpenHackersClub/gctrl/issues/251) |
| Agents board view | `/agents` lanes, open and resume, gather, session-map pane, approve | P0 | Foundation | [#252](https://github.com/OpenHackersClub/gctrl/issues/252) |
| Issue board view | Kanban, drag between columns, auto-dispatch, issue detail, create issue | P1 | Foundation | [#253](https://github.com/OpenHackersClub/gctrl/issues/253) |
| Gantt view | Time axis, drag to reschedule, unscheduled tray | P2 | Issue board view | [#254](https://github.com/OpenHackersClub/gctrl/issues/254) |
| Analytics views | Overview, Sessions with SSE, Usage, Evals, Contributions | P1 | Foundation | [#255](https://github.com/OpenHackersClub/gctrl/issues/255) |
| Schedule and settings views | `/schedule` and `/settings/macos-spaces` | P1 | Foundation | [#256](https://github.com/OpenHackersClub/gctrl/issues/256) |
| Packaging and updates | Universal2 bundle, signing, notarization, DMG, updater choice | P0 | Native shell parity | [#257](https://github.com/OpenHackersClub/gctrl/issues/257) |
| Cutover | Parity and performance budgets met; Electron sources removed | P1 | All rows above | [#258](https://github.com/OpenHackersClub/gctrl/issues/258) |
| Official GPUI crate | Move from gpui-kit's bundled `gpui-pre` to the `gpui` crate from zed-industries/gpui | P2 | Foundation | [#276](https://github.com/OpenHackersClub/gctrl/issues/276) |

**Done when:** a fresh install of the GPUI `gctrl.app` keeps the operator's Login Item, URL handler and vault, every desktop view works, and the release build meets the budgets in desktop-gpui.md § Performance Budgets.

## Backlog (unprioritized)

- Protobuf OTLP support (currently JSON only)
- Web dashboard (Cloudflare Pages + DuckDB WASM)
- Browser control (CDP daemon with ref system)
- Research Assistant application (semantic search over crawled docs)
- Code Review Bot application (PR review with trace context)
- Incident Response application (alert triage, runbook execution)
- `gctrl spec` utility (spec audit, review, gap analysis)

## Open Questions

- [ ] Protobuf vs JSON-only for OTLP ingestion — needed by M3
- [ ] DuckDB WASM for Cloudflare Workers dashboard — needed by M3
- [ ] Scheduler adapter selection (launchd vs cron vs DO Alarms) — needed by M2
