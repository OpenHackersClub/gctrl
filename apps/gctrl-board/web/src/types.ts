// ── Analytics / Sessions (kernel HTTP API) ──

export type CreatedBy = "scheduler" | "otel_ingest" | "api" | "unknown"

/** UI shorthand for the spec's derived view (analytics §1).
 *  internal = {scheduler, api}, external = {otel_ingest}. */
export type SessionKind = "all" | "internal" | "external"

export interface SessionSummary {
  id: string
  workspace_id: string
  device_id: string
  agent_name: string
  started_at: string
  ended_at: string | null
  status: "active" | "completed" | "failed" | "cancelled"
  total_cost_usd: number
  total_input_tokens: number
  total_output_tokens: number
  /** Provenance — newer kernels populate this; legacy DBs may report
   *  `unknown`. Always present in the wire format thanks to the serde
   *  default on the kernel side. */
  created_by: CreatedBy
}

// Mirrors the kernel's `Analytics` struct (gctrl-core/src/types.rs:213).
// Note: `active_sessions` is NOT part of this response — derive it
// client-side from `sessions.list({ status: "active" })`.
export interface AnalyticsOverview {
  total_sessions: number
  total_spans: number
  total_cost_usd: number
  total_input_tokens: number
  total_output_tokens: number
}

export interface CostByModel {
  model: string
  cost: number
  calls: number
}

export interface CostByAgent {
  agent: string
  cost: number
  sessions: number
}

export interface CostAnalytics {
  by_model: CostByModel[]
  by_agent: CostByAgent[]
}

export interface DailyEntry {
  date: string
  sessions: number
  spans: number
  cost_usd: number
}

export interface LatencyByModel {
  model: string
  p50_ms: number
  p95_ms: number
  p99_ms: number
}

export interface LatencyAnalytics {
  by_model: LatencyByModel[]
}

export interface SpanDistEntry {
  type: string
  count: number
  percentage: number
}

export interface SpanAnalytics {
  distribution: SpanDistEntry[]
}

export interface ScoreSummary {
  name: string
  pass: number
  fail: number
  total: number
  pass_rate: number
  avg_value: number
}

export interface AlertRule {
  id: string
  name: string
  condition_type: string
  threshold: number
  action: string
  enabled: boolean
}

export interface TraceTreeNode {
  span_id: string
  type: string
  operation: string | null
  model: string | null
  input_tokens: number | null
  output_tokens: number | null
  cost_usd: number | null
  duration_ms: number | null
  status: string
  children?: TraceTreeNode[]
}

export interface TraceTreeResponse {
  session: {
    id: string
    agent_name: string
    status: string
    total_cost_usd: number
    total_input_tokens: number
    total_output_tokens: number
    started_at: string
  }
  spans: TraceTreeNode[]
  span_count: number
  scores?: Array<{ name: string; value: number; source: string }>
  tags?: Array<{ key: string; value: string }>
}

// ── Prompt bodies (llm-relay M2 — per-session turn list) ──
//
// Shape returned by `GET /api/sessions/{id}/prompts`. Both relay capture
// and direct OTLP-attribute capture write into the same `prompt_bodies`
// table, so the UI doesn't care which path produced the row.

export interface PromptTurn {
  id: string
  session_id: string
  span_id: string | null
  trace_id: string | null
  turn_ordinal: number
  role: string
  content: string
  fingerprint: string
  tokens: number | null
  created_at: string
}

export interface PromptList {
  count: number
  prompts: PromptTurn[]
}

// ── Contributions (analytics §M5) ──

/** A single PR (commits will follow when the route adds them) joined
 *  to a kernel session via its `Session-Id:` trailer. Rows without a
 *  session_id are unattributed but still surfaced — the spec is
 *  loss-tolerant on inference. */
export interface ContributionRow {
  type: "pr" | "commit"
  /** PR number for `type=pr`; `0` for `type=commit` (SHA-keyed). */
  number: number
  /** Commit SHA — present only on `type=commit` rows. */
  sha?: string
  title: string
  url: string
  state: string
  branch: string | null
  author: string
  created_at: string | null
  merged_at: string | null
  /** Trailer-extracted session id; null when no trailer / no match. */
  session_id: string | null
  session_agent: string | null
  /** Provenance of the joined session — null when unattributed. */
  created_by: CreatedBy | null
}

export interface ContributionsResponse {
  contributions: ContributionRow[]
}

// ── Network traffic (analytics §M4) ──

/** Aggregate traffic stats from `/api/net/stats?since=`. Mirrors
 *  `gctrl_core::TrafficStats`. by_host / by_status are tuples to match
 *  the kernel wire format (`Vec<(String, u64)>` → `[host, count][]`). */
export interface NetTrafficStats {
  total_requests: number
  total_request_bytes: number
  total_response_bytes: number
  by_host: Array<[string, number]>
  by_status: Array<[number, number]>
}

export interface NetDomain {
  host: string
  requests: number
  request_bytes: number
  response_bytes: number
}

export interface NetDomainsResponse {
  domains: NetDomain[]
}

export interface NetDailyEntry {
  date: string
  requests: number
  request_bytes: number
  response_bytes: number
}

export interface NetDailyResponse {
  daily: NetDailyEntry[]
}

/** A single proxied request returned by `/api/net/logs`. session_id
 *  stays null until the proxy gains per-session attribution (spec
 *  Kernel Dependencies §2). */
export interface NetTrafficRecord {
  id: string
  timestamp: string
  method: string
  url: string
  host: string
  status_code: number
  request_size_bytes: number
  response_size_bytes: number
  duration_ms: number
  session_id: string | null
}

export type IssueStatus =
  | "backlog"
  | "todo"
  | "in_progress"
  | "in_review"
  | "done"
  | "cancelled"

export type Priority = "urgent" | "high" | "medium" | "low" | "none"

export type AssigneeType = "human" | "agent"

export interface Assignee {
  id: string
  name: string
  type: AssigneeType
}

export interface Issue {
  id: string
  project_id: string
  title: string
  description?: string
  status: IssueStatus
  priority: Priority
  assignee_id?: string
  assignee_name?: string
  assignee_type?: AssigneeType
  labels: string[]
  parent_id?: string
  created_at: string
  updated_at: string
  created_by_id: string
  created_by_name: string
  created_by_type: AssigneeType
  session_ids: string[]
  total_cost_usd: number
  total_tokens: number
  pr_numbers: number[]
  blocked_by: string[]
  blocking: string[]
  acceptance_criteria: string[]
  github_issue_number?: number
  github_url?: string
  start_date?: string | null
  due_date?: string | null
}

export interface Project {
  id: string
  name: string
  key: string
  counter: number
  github_repo?: string
}

export interface MoveIssueResult {
  issue: Issue
  task_id: string | null
  dispatched: boolean
}

/** Gantt summary row — narrower shape than Issue (what GET /gantt returns). */
export interface GanttIssue {
  id: string
  project_id: string
  title: string
  status: IssueStatus
  priority: Priority
  assignee_id: string | null
  assignee_name: string | null
  assignee_type: AssigneeType | null
  parent_id: string | null
  start_date: string | null
  due_date: string | null
}

export interface GanttView {
  range: { min: string | null; max: string | null }
  issues: GanttIssue[]
}

export interface IssueEvent {
  id: string
  issue_id: string
  event_type: string
  actor_id: string
  actor_name: string
  actor_type: AssigneeType
  timestamp: string
  data: unknown
}

export interface Comment {
  id: string
  issue_id: string
  author_id: string
  author_name: string
  author_type: AssigneeType
  body: string
  created_at: string
  session_id?: string
}

export const ISSUE_STATUSES: IssueStatus[] = [
  "backlog",
  "todo",
  "in_progress",
  "in_review",
  "done",
  "cancelled",
]

export const STATUS_LABELS: Record<IssueStatus, string> = {
  backlog: "Backlog",
  todo: "To Do",
  in_progress: "In Progress",
  in_review: "In Review",
  done: "Done",
  cancelled: "Cancelled",
}

export const PRIORITY_ORDER: Priority[] = ["urgent", "high", "medium", "low", "none"]

/* ── Team / Dispatch types ── */

export interface PersonaDefinition {
  id: string
  name: string
  focus: string
  prompt_prefix: string
  owns: string
  review_focus: string
  pushes_back: string
  tools: string[]
  key_specs: string[]
}

export interface TeamRecommendation {
  personas: PersonaDefinition[]
  rationale: string
}

export interface RenderedPrompt {
  persona_id: string
  name: string
  prompt: string
}

export interface TeamRenderResult {
  agents: RenderedPrompt[]
}

/* ── Inbox types ── */

/**
 * Terminal-app discriminator for `context.terminal`. Mirrors the kernel
 * driver's `gctrl_mac_comm::TerminalApp`.
 *
 * `unknown` is the explicit "we couldn't identify" value — the inbox UI
 * hides the Focus button for unknown.
 */
export type TerminalApp =
  | "iterm2"
  | "terminal"
  | "ghostty"
  | "vscode"
  | "warp"
  | "unknown"

/**
 * Captured terminal identity — present on `context.terminal` for
 * permission_request, agent_question, and any other kind originating from
 * a terminal-bound agent. Optional everywhere because older messages and
 * non-terminal sources don't carry it.
 */
export interface TerminalContext {
  app: TerminalApp
  bundle_id?: string
  session_id?: string
  window_id?: string
  tab_id?: string
  tty?: string
  pid?: number
  ppid?: number
  cwd?: string
  term_program?: string
  term_program_version?: string
  captured_at?: string
}

/**
 * `GET /api/comm/capabilities` response. Drives whether the Focus button
 * renders and what tooltip / re-grant prompt to show.
 */
export interface CommCapabilities {
  os: "macos" | "linux" | "windows" | "unknown" | string
  terminals: string[]
  notify: boolean
  automation_granted?: boolean | null
  captured_at: string
}

export interface InboxMessage {
  id: string
  thread_id: string
  source: string
  kind: string
  urgency: string
  title: string
  body?: string
  context: Record<string, unknown> & { terminal?: TerminalContext }
  status: string
  requires_action: boolean
  payload?: Record<string, unknown>
  duplicate_count: number
  snoozed_until?: string
  expires_at?: string
  created_at: string
  updated_at: string
}

export interface InboxThread {
  id: string
  context_type: string
  context_ref: string
  title: string
  project_key?: string
  pending_count: number
  latest_urgency: string
  created_at: string
  updated_at: string
}

export interface InboxAction {
  id: string
  message_id: string
  thread_id: string
  actor_id: string
  actor_name: string
  action_type: string
  reason?: string
  metadata?: Record<string, unknown>
  created_at: string
}

export interface InboxStats {
  total: number
  pending: number
  acted: number
  requires_action: number
  by_urgency: Record<string, number>
  by_kind: Record<string, number>
}

export type AcceptanceKind = "shell" | "test" | "http"
export type AcceptanceStatus = "pending" | "running" | "pass" | "fail"

export interface AcceptanceCheckRow {
  id: string
  issue_id: string
  check_idx: number
  kind: AcceptanceKind
  command: string
  status: AcceptanceStatus
  last_session_id: string | null
  last_run_at: string | null
  output: string | null
  created_at: string
  updated_at: string
}

export interface AcceptanceRollup {
  total: number
  passed: number
  failed: number
  pending: number
  running: number
  checks: AcceptanceCheckRow[]
}

/* ── Schedule (M1a kernel substrate) ── */

/** Lowercase-serialised on the wire (kernel `ScheduleHealth` enum). */
export type ScheduleHealth = "green" | "amber" | "red" | "pending" | "paused"

export type ScheduleTargetKind = "http" | "exec"

/** Per-row schedule shape from `GET /api/schedules`. The `health`
 *  field is a kernel-computed derived column (spec § 5.6) — never
 *  recompute on the client. */
export interface Schedule {
  id: string
  name: string
  cron: string
  target_kind: ScheduleTargetKind
  target_url: string
  target_method: string
  body_json: unknown | null
  headers_json: Record<string, string> | null
  command: string[] | null
  cwd: string | null
  env_keys: string[] | null
  timeout_secs: number
  enabled: boolean
  next_run_at: string | null
  last_run_at: string | null
  last_status: number | null
  last_response: string | null
  last_error: string | null
  run_count: number
  failure_count: number
  created_at: string
  updated_at: string
  /** Optional — populated by the storage read path; absent on rows
   *  freshly built in tests. SPA assumes presence on real responses. */
  health?: ScheduleHealth
}

/** Kernel-side aggregate from `GET /api/schedules/summary` (spec § 5.6). */
export interface SchedulesSummary {
  total: number
  by_health: {
    green: number
    amber: number
    red: number
    pending: number
    paused: number
  }
  runs_last_24h: {
    success: number
    failure: number
  }
}

export type ScheduleRunStatus =
  | "success"
  | "failure"
  | "timed_out"
  | "refused"
  | "interrupted"

export type ScheduleFireKind = "cron" | "manual"

/** One fire of a schedule. From `GET /api/schedules/{id}/runs` and
 *  `GET /api/schedules/runs`. Spec § 5.1. */
export interface ScheduleRun {
  id: string
  schedule_id: string
  started_at: string
  finished_at: string | null
  status: ScheduleRunStatus
  fire_kind: ScheduleFireKind
  exit_code: number | null
  http_status: number | null
  response_preview: string | null
  error_preview: string | null
  duration_ms: number | null
  created_at: string
}

export interface ScheduleRunsResponse {
  schedule_id: string
  schedule_name: string
  runs: ScheduleRun[]
}

export interface ScheduleRunsGlobalResponse {
  runs: ScheduleRun[]
}

export interface ScheduleRunNowResult {
  id: string
  name: string
  fired: boolean
  status: number | null
  error: string | null
}

// ── Agent panel (kernel driver-agents, /api/agents) ──
// Spec: vault/specs/architecture/apps/agent-panel.md § Model.

export type AgentHarness = "claude-code" | "codex" | "hermes" | "pi" | "antigravity"

/** Kernel-derived state. Needs you is computed by the board from the inbox. */
export type AgentRunState = "running" | "idle" | "resumable" | "done"

export interface AgentLive {
  pid: number
  tty: string | null
  status: "busy" | "idle" | "unknown"
}

export interface AgentPr {
  number: number
  url: string
  repository: string | null
}

/** Where a run's work stands, as the agent last reported it (Claude session map). */
export interface AgentProgress {
  status: string | null
  summary: string | null
  current_step: string | null
  steps_done: number
  steps_total: number
}

/** Session map (spec § Model): what a session reports about its own work. */
export interface MapStep {
  text: string
  status: "pending" | "in_progress" | "completed"
}

export interface MapHandoff {
  who: string
  type: "signoff" | "ops" | "task"
  action: string
  why?: string | null
  n?: number | null
  pinned?: boolean
}

export interface MapRef {
  kind: "pr" | "issue"
  repo: string
  number: number
  url: string
  roles: string[]
  title?: string | null
  state?: string | null
}

export interface MapReport {
  slug: string
  url?: string | null
  path?: string | null
  unanswered?: number | null
  done?: boolean
}

export interface RunLinks {
  refs: MapRef[]
  reports: MapReport[]
  /** When the map last changed, else the run's `updated_at`. */
  at: string
}

export interface SessionMap {
  /** `session-map` (Claude Code mod store), `transcript`, or `kernel` (reported via the API). */
  source: string
  name?: string | null
  goal?: string | null
  goal_pinned?: boolean
  goal_paused_for?: string | null
  status?: string | null
  summary?: string | null
  steps: MapStep[]
  handoffs: MapHandoff[]
  refs: MapRef[]
  reports: MapReport[]
  repo?: string | null
  branch?: string | null
  updated_at?: string | null
}

export interface AgentRun {
  id: string
  harness: AgentHarness
  native_id: string
  title: string
  name: string | null
  project_key: string
  cwd: string
  cwd_exists: boolean
  worktree: string | null
  git_branch: string | null
  /** The outcome the run is working toward. */
  goal?: string | null
  progress?: AgentProgress | null
  /** Full session map; only `GET /api/agents/{id}` carries it. */
  map?: SessionMap | null
  /** The map's refs and reports plus the run's PR; only the list carries it. */
  links?: RunLinks | null
  last_prompt: string | null
  pr: AgentPr | null
  cost_usd: number | null
  tokens: number | null
  model: string | null
  started_at: string
  updated_at: string
  headless: boolean
  archived: boolean
  stale: boolean
  live: AgentLive | null
  state: AgentRunState
  resume_command: string | null
}

export interface AgentRunsResponse {
  generated_at: string
  runs: AgentRun[]
  hidden: { headless: number; stale: number }
  /** Runs a gather waits on until their turn ends. */
  gather_queue?: string[]
}

/** One run's outcome in `POST /api/agents/gather`. */
export interface AgentGatherItem {
  id: string
  action: "resumed" | "moved" | "queued" | "stopped" | "skipped"
  detail?: string | null
}

export interface AgentGatherResult {
  window_id: number | null
  items: AgentGatherItem[]
}

/** `POST /api/agents/{id}/open`. `action` is `focused` | `launched` | `none`,
 *  prefixed `would_` on a dry run. */
export interface AgentOpenResult {
  action: string
  detail?: string | null
  command?: string | null
}

/** A project a new run can start in (`GET /api/agents/projects`). */
export interface AgentStartProject {
  key: string
  /** The project's main Git checkout: the new run's working directory. */
  dir: string
  /** Newest activity of the project's runs. */
  updated_at: string
  runs: number
  live: number
}

export interface AgentStartOptions {
  /** Newest activity first. */
  projects: AgentStartProject[]
  /** Harnesses that start a run with a first prompt. */
  harnesses: AgentHarness[]
}

export interface AgentStartRequest {
  project: string
  harness: AgentHarness
  /** The first prompt; empty starts the harness with none. */
  prompt: string
}
