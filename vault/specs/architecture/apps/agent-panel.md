# Agent Panel

> A kanban board of every coding-agent conversation on the machine: Claude Code, Codex, Hermes Agent, Pi and Antigravity CLI. Columns show state, swimlanes group runs by project, and a click focuses the live terminal pane or resumes the conversation in iTerm2. Selected runs can be gathered into one iTerm2 window on a chosen macOS Space, and the New agent page starts Claude Code or Codex in a project with a first prompt. The board rebuilds from the harnesses' own stores, so it survives an app restart and a reboot.

**Status**: in progress. Slices: [ROADMAP § Agent Panel](../../gctrl/ROADMAP.md#agent-panel--in-progress).
**Scope**: kernel driver `gctrl-driver-agents`, mac-comm `launch`, `open_window`, `focus_tty` and `close_tty`, driver-macos `switch_to`, the gctrl-board `/agents` and `/agents/new` pages.
**Related**: [adr-session-is-the-spine.md](adr-session-is-the-spine.md), [cc-permission-hook.md](cc-permission-hook.md), [mac-comm.md](../kernel/mac-comm.md), [driver-macos.md § Switching Spaces](../kernel/driver-macos.md#switching-spaces).

## Terms

1. **Harness**: the agent CLI that owns a conversation. Values: `claude-code`, `codex`, `hermes`, `pi`, `antigravity`.
2. **Adapter**: the driver module that reads one harness's store and attributes its processes. Each adapter returns run records; the index turns records into runs.
3. **Run**: one conversation in one harness, identified by `<harness-prefix>:<native id>` (`claude:…`, `codex:…`, `hermes:…`, `pi:…`, `antigravity:…`).
4. **Live**: a harness process for the run exists. See § Liveness.
5. **Headless**: a run with no interactive terminal: Codex `source = exec`, a Claude transcript whose `entrypoint` is `sdk-cli`, or a Hermes session whose `source` is neither `cli` nor `tui` (gateway sessions such as Telegram and cron), or an Antigravity run whose process has no tty or runs in print mode (`-p`, `--print`, `--prompt`).
6. **Stale**: a run that is not live and has no activity for 7 days or more.
7. **Gather**: resuming a set of runs as tabs of one new iTerm2 window on one Space.
8. **Message**: one Claude Code cross-session message. The sender's transcript holds a `SendMessage` tool call with `recipient_kind = "session"` whose result carries `msg_id`; the receiver's transcript holds a `user` line whose `origin` has `kind = "peer"` and the same `msg_id`.
9. **Task graph**: one run's work as nodes and edges: its goal, steps, tasks, sub-agents, messages sent, hand-offs and GitHub refs, with the captures on each node (§ Task graph).
10. **Session map**: what a session reports about its own work: goal, status (`active`, `blocked`, `handoff`, `done`) with a one-line summary, steps, open hand-offs, GitHub refs and reports. The shape follows the Claude Code session-map mod and is harness-neutral.
11. **Capture**: an image a run produced while it worked: a screenshot a tool returned, an image file the run read, or a file the run posted (§ Captures).

## Sources

The driver reads harness stores and never writes them.

| Harness | Store | Fields |
| --- | --- | --- |
| Claude Code | `<config>/projects/<cwd-slug>/<uuid>.jsonl` (top level only; subagent transcripts are excluded) | `cwd`, `gitBranch`, `timestamp`, `entrypoint`, `custom-title.customTitle`, `agent-name.agentName`, `last-prompt.lastPrompt`, `pr-link.{prNumber,prUrl,prRepository}`, `cost-state.totalCostUSD` |
| Claude Code | Session-map records in the same transcript: `assistant` → `tool_use` named `*session-map__update` (input `goal`, `status`, `summary`, `steps`), its `tool_result` (the printed map: `Session <name> […]`, `Goal:`, `Status: <status> — <summary>`, `Steps:` lines `- [x]`, `- [>]`, `- [ ]`), and `attachment` of type `goal_status` (`/goal` `condition`) | goal, session name, status, summary, steps |
| Claude Code | `<config>/plugins/store/session-map_*.json` (the session-map mod's store) | `map:<session id>` → `map`: `name`, `goal`, `isGoalPinned`, `goalPausedFor`, `status`, `summary`, `steps`, `handoffs`, `refs`, `reports`, `where.{repo,branch}`, `updatedAt` |
| Any harness | `<data dir>/gctrl/agent-maps/<harness>_<native id>.json`, written by `POST /api/agents/{id}/map` | The session map in the gctrl shape |
| Claude Code | `<config>/sessions/<pid>.json` (live registry) | `pid`, `sessionId`, `cwd`, `status` (`busy`, `idle`, `shell`), `procStart`, `kind` |
| Codex | `$CODEX_HOME/state_<n>.sqlite` → `threads` (highest `<n>` wins; default `~/.codex`) | `id`, `cwd`, `name`, `title`, `first_user_message`, `git_branch`, `git_origin_url`, `tokens_used`, `model`, `archived`, `source`, `thread_source`, `created_at_ms`, `updated_at_ms`, `rollout_path` |
| Codex | `$CODEX_HOME/goals_<n>.sqlite` → `thread_goals` (highest `<n>` wins) | `thread_id`, `objective`, `status` (`active`, `paused`, `blocked`, `usage_limited`, `budget_limited`, `complete`), `updated_at_ms` |
| Codex | Tail of the thread's rollout JSONL | Last `response_item` message with `role = user`; last `event_msg` of type `task_started`, `task_complete` or `turn_aborted` |
| Hermes Agent | `$HERMES_HOME/state.db` → `sessions`, `messages` (default `~/.hermes`) | `sessions.{id, source, cwd, title, model, started_at, ended_at, end_reason, parent_session_id, archived, input_tokens, output_tokens, actual_cost_usd, estimated_cost_usd}`; per session the first and last `user` message, and the role and `tool_calls` of the newest message |
| Pi | `<sessions>/--<cwd>--/<timestamp>_<id>.jsonl`, where `<sessions>` is `$PI_CODING_AGENT_SESSION_DIR`, else `$PI_CODING_AGENT_DIR/sessions`, else `~/.pi/agent/sessions` | Header `session.{id, cwd, timestamp}`; `session_info.name`; `model_change.modelId`; `message.message.{role, content, model, stopReason}` |
| Antigravity | `~/.gemini/antigravity-cli/conversation_summaries.db` → `conversation_summaries` (no environment variable moves the store) | `conversation_id`, `title`, `preview`, `workspace_uris` (JSON array of `file://` URIs; the first is the cwd, percent-decoded), `last_modified_time`, `last_user_input_time`, `status` (`CASCADE_RUN_STATUS_RUNNING`, `CASCADE_RUN_STATUS_IDLE`), `killed`, `parent_conversation_id`; the unset time is `0001-01-01 00:00:00+00:00` |
| Antigravity | Last 1 MiB of `~/.gemini/antigravity-cli/history.jsonl` | Entries with a `conversationId` and no `type` of `slash_command`: `display` (the prompt), `timestamp` (ms) |
| Antigravity | `~/.gemini/antigravity-cli/presence/<conversation id>.lock`, open in the running `agy` process (`lsof -p`) | Which conversation a process runs |
| All | `ps -axo pid=,lstart=,tty=,command=` with `LC_ALL=C TZ=UTC`, and `lsof -a -d cwd` | pid liveness, process start time, tty, argv and cwd |

Rules:

1. `<config>` is every Claude Code config dir: `~/.claude`, `~/.claude/clients/*`, `~/.claude-*` and `~/.config/claude/*`. These are the places a per-project `CLAUDE_CONFIG_DIR` (set by direnv) points. Each config dir keeps its own live registry. Their `projects/` dirs are often symlinks to one store, so the driver scans each real path once.
2. The driver never opens `<config>/sessions/*.key`. Those files hold socket credentials.
3. Codex rows with `thread_source` other than `user` (guardian reviews, subagents) are excluded.
4. The driver parses JSONL transcripts (Claude, Pi) incrementally from the last byte offset. A file read for the first time is parsed whole when it is at most 576 KiB, else as its first 64 KiB and last 512 KiB. A file that shrinks is parsed again from the start.
5. SQLite stores (Codex, Hermes, Antigravity) open with `mode=ro`. When the harness is not running, the WAL index is absent and a read-only connection cannot create it. The driver then opens the database with `immutable=1`, which is safe because with no `-wal` file the main database file holds every committed write. Queries read `PRAGMA table_info` first and treat missing columns as `NULL`.
6. Hermes context compression ends a session with `end_reason = 'compression'` and continues in a child session. A chain MUST retain the oldest session's run identity, `started_at` and first prompt; `native_id` MUST identify the newest session for resuming. Hermes rows with active-message tracking (`messages.active`) count only active messages.
7. A session-map tool result follows its call and prints the whole map, so it overrides the call's input. Only transcript lines that name `session-map__update`, `goal_status`, or a printed `Goal:` / `Status:` line are parsed in full. When a first read of a transcript changed in the last 7 days finds no printed map in its tail, the driver scans the skipped middle backward, up to 64 MiB, and stops at the newest printed map.
8. A run's session map comes from the first source that holds it: for Claude Code, the session-map mod's store, then the transcript; for Codex, the thread's `/goal`. A map reported to the kernel replaces a Claude Code map when its `updated_at` is newer. On a Codex run the reported map keeps the `/goal` objective as its pinned goal, and takes the goal's status when the goal changed last. The mod's store is read again only when its file changes; when two config dirs hold the same session, the newer map wins. Store fields of an unknown shape are read leniently.
9. A Codex `/goal` maps to a pinned goal with status `active` (`active`), `blocked` (`blocked`, `usage_limited`, `budget_limited`, the last two with the limit as summary), `done` (`complete`), or no status with summary `Goal paused` (`paused`).
10. A prompt shown on a card excludes harness-injected text: lines that start with `<`, the AGENTS.md preamble, and messages relayed from another agent session.
11. An Antigravity row with a `parent_conversation_id` whose parent row exists is a sub-agent, not a run. It folds into its top-level ancestor: the run is busy while the conversation or a descendant has `status = CASCADE_RUN_STATUS_RUNNING` and `killed` is not set, `updated_at` is the newest `last_modified_time` among them, and a lock held for a sub-agent's conversation attributes its process to the ancestor. A conversation with no `last_modified_time` uses `last_user_input_time`, else its latest prompt in `history.jsonl`, else the Unix epoch. `started_at` is the first prompt in `history.jsonl`, else `updated_at`. The title is the row's `title`, else its `preview`, else the last prompt; `name` is the row's `title`. A conversation with no `file://` workspace uses the home directory. The store records no cost, token count or model that the driver reads.

## Liveness

1. **Claude Code**: a registry entry MUST have a live pid whose normalized process start time equals its `procStart`. An entry without `procStart` MUST identify a `claude` CLI process instead.
2. **Codex, Hermes, Pi, Antigravity**: the driver attributes harness processes to runs.
   1. A harness process is one whose executable is the harness name (`codex`, `hermes`, `pi`, `agy`), or an interpreter (`node`, `bun`, `deno`, `python`, `python3`, `python3.N`) whose first argument is a script with that name. Codex processes inside an `.app` bundle are excluded.
   2. One process per tty counts: the lowest pid, which is the parent of any helper it spawned.
   3. A process whose argv contains a run id belongs to that run. For Hermes, an id earlier in a compression chain belongs to the chain's run.
   4. Otherwise the process belongs to the most recently updated unclaimed interactive run whose cwd equals the process cwd (`lsof`).
   5. Antigravity: a process that holds `presence/<id>.lock` open runs conversation `<id>`, tty or not, and rules 2 to 4 apply only to the `agy` processes that hold none. Lock files remain after `agy` exits, so only a lock a process holds open counts.

## Model

The index lives in kernel memory. It is built on a background thread at kernel start and refreshed when `GET /api/agents` is called more than 2 s after the last refresh. Mirroring runs into the `sessions` table is tracked in #240.

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | string | `<harness-prefix>:<conversation id>`; Hermes uses the compression chain's root id, other harnesses use `native_id` |
| `harness` | `claude-code` \| `codex` \| `hermes` \| `pi` \| `antigravity` | Owning harness |
| `native_id` | string | The harness's own session or thread id |
| `title` | string | Claude custom title; Codex thread name or title; Hermes session title; Pi session name; Antigravity title, else preview; else the first prompt (cut to 120 chars) |
| `name` | string \| null | Claude `agent-name` (the `/rename` name), else the session-map name; Codex thread name; Hermes title; Pi session name; Antigravity title |
| `project_key` | string | See § Project key |
| `cwd` | string | Working directory of the run. A Hermes session or Antigravity conversation with no recorded cwd uses the home directory. |
| `cwd_exists` | boolean | Whether `cwd` exists now |
| `worktree` | string \| null | The cwd's directory name when the cwd is a linked git worktree |
| `git_branch` | string \| null | Branch at the last record (Claude, Codex) |
| `goal` | string \| null | The outcome the run works toward, cut to 160 chars. Claude: the session-map goal (which already reflects `/goal`), else the `/goal` condition. Codex: the generated thread name, unless `/rename` replaced it with an `s-` handle or it equals the title. |
| `map` | session map \| null | The full session map (§ Terms), with `source` = `session-map`, `transcript` or `kernel`. Only `GET /api/agents/{id}` carries it; the list leaves it out. |
| `links` | `{refs, reports, at}` \| null | The map's GitHub refs and reports, plus the run's `pr` when the map lacks it; `at` is the map's `updated_at`, else the run's. Only the list carries it, for the lane's links line. Null when there are none. |
| `progress` | `{status, summary, current_step, steps_done, steps_total}` \| null | Claude session map: `status` (`active`, `blocked`, `handoff`, `done`), the one-line summary, the step in progress (else the first pending step), and step counts. Null when the session never reported a map. |
| `last_prompt` | string \| null | Last user prompt, cut to 200 chars |
| `pr` | `{number, url, repository}` \| null | Last `pr-link` record (Claude) |
| `cost_usd` | number \| null | Claude `cost-state.totalCostUSD`; Hermes actual, else estimated, cost |
| `tokens` | number \| null | Codex `tokens_used`; Hermes input plus output tokens |
| `model` | string \| null | Codex, Hermes or Pi model |
| `started_at`, `updated_at` | RFC 3339 | First and last activity |
| `headless`, `archived`, `stale` | boolean | See § Terms. `archived` is Codex or Hermes `archived = 1`. |
| `live` | `{pid, tty, status}` \| null | `status` is `busy`, `idle` or `unknown` (Claude `shell`) |
| `state` | `running` \| `idle` \| `resumable` \| `done` | See § States |
| `resume_command` | string \| null | Display copy of the launch command; null when `cwd_exists` is false |

## Project key

1. When the cwd exists, the key is the basename of `git remote get-url origin` without `.git`. Otherwise it is the basename of `git rev-parse --show-toplevel`. Otherwise it is the cwd basename. This is the rule in `shell/hooks/claude-code-inbox.sh`.
2. A Codex thread with `git_origin_url` uses that URL directly.
3. A cwd under `~/wt/<path>/<name>` MUST resolve through the canonical Git checkout at `~/workspaces/<path>`, including nested or removed cwd directories, and `<name>` MUST identify its worktree. When the cwd is gone, a cwd under `<repo>/.claude/worktrees/<name>` resolves through `<repo>`. Any other cwd resolves through its nearest existing ancestor.
4. The key keeps only `[A-Za-z0-9._-]` and is cut to 64 characters.
5. A cwd under `~/Documents`, `~/Desktop`, `~/Downloads` or `~/Library/Mobile Documents`, or on a volume other than the home directory's, is keyed by its directory name, with no git call. macOS guards those locations with a privacy prompt; a read inside them from the kernel raises the prompt and blocks until it is answered.
6. A git call that takes longer than 3 s is abandoned and counts as no repository, so rule 1 falls back to the cwd basename.
7. The index records each run's checkout, the main working tree of its repository: the `~/workspaces/<path>` checkout for a cwd under `~/wt/<path>/<name>`, the directory that holds the shared `.git` for any other linked worktree, otherwise `git rev-parse --show-toplevel`. A run that rule 5 or 6 keeps from git has no checkout. The checkout is not part of the run JSON; § Start a run reads it.

## States

| State | Column | Condition |
| --- | --- | --- |
| `running` | Running | Live, and `live.status = busy` |
| `idle` | Idle | Live, and not running |
| `resumable` | Resumable | Not live |
| `done` | Done | `archived` |

`live.status` is `busy` while a turn is open:

| Harness | Busy when |
| --- | --- |
| Claude Code | Registry `status = busy` |
| Codex | The rollout's last turn event is `task_started`; with no turn event in the tail, the rollout changed in the last 10 s |
| Hermes Agent | The newest message has role `user` or `tool`, or role `assistant` with tool calls |
| Pi | The newest message has role `user` or `toolResult`, or role `assistant` with `stopReason = toolUse` |
| Antigravity | The conversation or a sub-agent has `status = CASCADE_RUN_STATUS_RUNNING` and `killed` is not set |

The **Needs you** column is computed by the board. A live run is in Needs you when an open inbox message with `requires_action = true` has `context.session_id` equal to the run's `native_id`, or when its `progress.status` is `blocked` or `handoff`. The kernel driver makes no assumptions about apps.

## HTTP API

`GET /api/agents?include_headless=false&include_stale=false`

```json
{
  "generated_at": "2026-11-28T09:00:00Z",
  "runs": [ { "id": "claude:26e3…", "harness": "claude-code", "state": "idle", "…": "…" } ],
  "hidden": { "headless": 12, "stale": 340 },
  "gather_queue": ["codex:01a0…"]
}
```

`POST /api/agents/{id}/open?dry_run=false`

| Case | Status | Body |
| --- | --- | --- |
| Live, and the pane is found by tty in iTerm2 or Terminal.app | 200 | `{"action":"focused","detail":"iTerm2"}` |
| Live, and no pane matches the tty | 200 | `{"action":"none","detail":"terminal_not_found"}` |
| Not live | 200 | `{"action":"launched","command":"cd '…' && claude --resume …"}` |
| `dry_run=true` | 200 | The same body with no AppleScript run, and `action` prefixed `would_` |
| Unknown id | 404 | `unknown run` |
| Not live and `cwd_exists = false` | 409 | `cwd_missing` |
| Automation denied | 403 | From mac-comm |

`POST /api/agents/{id}/approve?dry_run=false` MUST receive `{"n": 1, "expected": <MapHandoff>}` with the complete displayed row. It types `\1 approve` and Return into the run's iTerm2 session, the operator's answer to hand-off row `\1`. The session stays where it is.

| Case | Status | Body |
| --- | --- | --- |
| Typed into the iTerm2 session whose tty matches | 200 | `{"action":"typed","detail":"iTerm2","command":"\\1 approve"}` |
| No iTerm2 session has the tty | 200 | `{"action":"none","detail":"terminal_not_found"}` |
| `dry_run=true` | 200 | `{"action":"would_type","detail":"<tty>","command":"\\1 approve"}` |
| Unknown id | 404 | `unknown run` |
| The map has no hand-off with that `n` | 409 | `hand-off \1 is no longer open` |
| The current row differs from `expected` | 409 | `hand-off \1 changed; refresh before approving` |
| Not live, or live with no tty | 409 | `the session is not running` / `the session has no terminal` |
| Live status `busy` or `unknown` | 409 | `the agent is mid-turn; approve once the turn ends` |
| Sent by a process inside a live agent run | 403 | `an approval comes from the operator, not from inside agent run <id>` |

1. Only an idle run takes the answer. Mid-turn, a permission or approval prompt can be open, and a typed `1` would answer the prompt instead.
2. The kernel MUST refresh liveness and the map before checking. It MUST reject a row whose number, recipient, type, action, reason or pin state differs from `expected`, including a replacement that reuses the same number.
3. The line and the Return go as two writes 0.3 s apart. A terminal UI that reads both in one chunk takes it for a paste and inserts the Return as a newline.
4. The kernel composes the line from `n`; mac-comm accepts one line of printable ASCII (1 to 200 characters) and passes it to AppleScript as an `argv` item.
5. The kernel finds the process that sent the request from the connection's peer address (`lsof` on the loopback socket) and refuses it when that process is a live run's process or a descendant of one. The desktop app and the operator's shell run outside every run. A process that detaches from its run's process tree escapes this check; telling the operator's client from an agent outright needs a credential per client.

`POST /api/agents/gather` with `{"ids": ["claude:…", "codex:…"], "close_old": true}`

```json
{
  "window_id": 4012,
  "items": [
    { "id": "claude:26e3…", "action": "moved", "detail": "closed old iTerm2 pane" },
    { "id": "codex:01a0…", "action": "queued", "detail": "waits for its turn to end" },
    { "id": "pi:019a…", "action": "skipped", "detail": "cwd_missing" }
  ]
}
```

| `action` | Meaning |
| --- | --- |
| `resumed` | Not live; resumed in the gather window |
| `moved` | Was idle; stopped, then resumed in the gather window |
| `queued` | Mid-turn or status unknown; moves when its turn ends |
| `stopped` | Stopped, but the resume failed; the run is Resumable on the board |
| `skipped` | `unknown_run`, `already_queued`, `cwd_missing`, `invalid_id`, `no_tty` or `did_not_exit` |

A body with no ids returns 400. When opening the window fails, the call returns the mac-comm error status (403 when Automation is denied) and no run is stopped.

`DELETE /api/agents/{id}/gather` removes a run from the gather queue (204).

`GET /api/agents/{id}` returns one run with its `map`.

`GET /api/agents/projects` returns the projects a run can start in and the harnesses that start with a prompt (§ Start a run):

```json
{
  "projects": [
    { "key": "api", "dir": "/Users/me/workspaces/acme/api", "updated_at": "2026-11-28T09:00:00Z", "runs": 12, "live": 1 }
  ],
  "harnesses": ["claude-code", "codex"]
}
```

`POST /api/agents?dry_run=false` with `{"project": "api", "harness": "claude-code", "prompt": "Fix the flaky test"}` starts a run:

| Case | Status | Body |
| --- | --- | --- |
| Started | 200 | `{"action":"launched","detail":"iTerm2","command":"cd '…' && … && claude -- \"$(command cat '…/prompt-x1Y2z3.txt')\""}` |
| `dry_run=true` | 200 | `{"action":"would_launch","detail":"<checkout>","command":"…"}`; no prompt file is written |
| No listed project has the key | 404 | `unknown project` |
| Harness with no start argv | 400 | `harness does not start with a prompt` |
| Prompt over 64 KiB after trimming | 413 | `prompt is over 64 KiB` |
| Prompt contains NUL | 400 | `prompt contains NUL` |
| Sent by a process inside a live agent run | 403 | `starting a run comes from the operator, not from inside agent run <id>`; the check is the one approval makes |
| Automation denied | 403 | From mac-comm |

`POST /api/agents/{id}/map` reports a session map for any harness, so a Codex, Hermes, Pi or Antigravity session (or a hook) can show the same goal, steps and hand-offs as a Claude session:

```json
{ "goal": "Fix billing rounding", "status": "active", "summary": "patch written",
  "steps": [{ "text": "repro", "status": "completed" }, { "text": "patch", "status": "in_progress" }],
  "handoffs": [{ "who": "operator", "type": "signoff", "action": "Approve the migration", "n": 1 }] }
```

1. The body takes the session-map update tool's fields (`goal`, `status`, `summary`, `name`, `steps`) plus `handoffs`, `clearHandoffs`, `refs`, `repo`, `branch` and `reply`. A field left out keeps its value; a list replaces the stored list.
2. `reply` is the text of the session's final reply. When it holds a hand-off table (header `\ | Who | Type | Action | Why`, as in the harness hand-off convention), the table's rows replace the hand-offs that are not pinned; a reply without one leaves them. The last such table outside a code fence counts. A row's `\N` is its `n`, the `[SignOff]`, `[Ops]` or `[Task]` tag its type, and the text after a leading emoji its `who`.
3. `{id}` is `<harness prefix>:<native id>` with a known prefix (400 otherwise). Only a process inside the live run `{id}` writes its map: the kernel finds the sending process from the connection's peer address, never from the body, and requires it to be the run's process or a descendant of it. 403 when it belongs to another run, to no run, or cannot be found. Another run's agent therefore cannot rewrite the hand-off rows the operator approves.
4. 400 when `status`, a step status or a hand-off type is outside its set, or past 50 steps, 30 hand-offs or 40 refs. Text is cut to 300 characters; refs keep `https://` URLs only.
5. The response is the stored map; the next list reflects it.

`POST /api/agents/map` takes the same body, for a command that runs inside a session and does not know its run id. The run is the live run that holds the sending process, found from the connection as above. An optional `pid` must belong to the same run. The response is `{"id", "map"}`; 403 when the sender is inside no live run, or `pid` is outside the sender's run.

`GET /api/agents/graph` returns the agent network (§ Agent network):

```json
{
  "generated_at": "2026-12-10T09:00:00Z",
  "complete": true,
  "runs": [ { "id": "claude:26e3…", "name": "docs-47", "state": "idle", "…": "…" } ],
  "agents": [ { "id": "who:codex", "label": "codex" } ],
  "edges": [
    { "from": "claude:26e3…", "to": "claude:9a1f…", "kind": "message", "count": 12,
      "first_at": "2026-12-08T10:00:00Z", "last_at": "2026-12-10T08:55:00Z",
      "summary": "Tell docs-47 the scope conflict, hold publishing" },
    { "from": "claude:9a1f…", "to": "who:codex", "kind": "handoff", "count": 1,
      "first_at": "2026-12-10T08:00:00Z", "last_at": "2026-12-10T08:00:00Z",
      "summary": "Review the migration" }
  ],
  "unresolved": 3
}
```

`runs` holds every run at either end of an edge, in the list shape, stale and headless included. `agents` holds hand-off recipients that name no run. `complete` is false while the first scan runs; the response then holds the edges found so far.

`GET /api/agents/{id}/tasks` returns one run's task graph (§ Task graph); 404 for an unknown id:

```json
{
  "id": "claude:26e3…",
  "complete": true,
  "nodes": [
    { "id": "goal", "kind": "goal", "label": "Agents view search", "status": "active" },
    { "id": "step:1", "kind": "step", "label": "Map the view", "status": "completed",
      "at": "2026-12-10T08:00:00Z", "done_at": "2026-12-10T08:20:00Z" },
    { "id": "task:1", "kind": "task", "label": "Write spec", "status": "in_progress", "detail": "specs/x.md" },
    { "id": "agent:a2ec5ae57a2975759", "kind": "subagent", "label": "Read npm docs", "status": "completed",
      "detail": "web-fetch · 42 s · 31k tok", "at": "2026-12-10T08:05:00Z" },
    { "id": "peer:claude:9a1f…", "kind": "peer", "label": "docs-47", "detail": "3 messages", "run": "claude:9a1f…" },
    { "id": "handoff:1", "kind": "handoff", "label": "\\1 operator — Approve the migration", "status": "signoff" },
    { "id": "ref:https://github.com/o/r/pull/271", "kind": "ref", "label": "o/r#271", "status": "merged",
      "url": "https://github.com/o/r/pull/271" }
  ],
  "edges": [
    { "from": "goal", "to": "step:1", "kind": "step" },
    { "from": "step:1", "to": "step:2", "kind": "next" },
    { "from": "step:1", "to": "agent:a2ec5ae57a2975759", "kind": "spawned" },
    { "from": "task:1", "to": "task:2", "kind": "blocks" },
    { "from": "step:1", "to": "peer:claude:9a1f…", "kind": "message" },
    { "from": "goal", "to": "handoff:1", "kind": "handoff" },
    { "from": "goal", "to": "ref:https://github.com/o/r/pull/271", "kind": "ref" }
  ],
  "captures": [
    { "id": "p.3f9c1d0a7b2e4c55", "node": "step:1", "source": "posted", "label": "search-flow.gif",
      "caption": "Typing filters the board", "media_type": "image/gif", "at": "2026-12-10T08:16:00Z" },
    { "id": "t.a2ec5ae57a2975759.5120.0", "node": "agent:a2ec5ae57a2975759", "source": "transcript",
      "label": "computer screenshot", "media_type": "image/jpeg", "at": "2026-12-10T08:14:00Z" },
    { "id": "t.main.183422.0", "node": "step:1", "source": "transcript", "label": "board.png",
      "media_type": "image/png", "at": "2026-12-10T08:12:00Z" }
  ],
  "truncated": { "tasks": 0, "subagents": 0, "captures": 0 }
}
```

Every node field other than `id`, `kind` and `label` is optional. `captures` lists the run's captures newest first (§ Captures); `caption` is optional.

`GET /api/agents/{id}/captures/{capture}` returns one capture's image with its `Content-Type` and `Cache-Control: private, max-age=31536000, immutable`. 404 when the run's task graph lists no capture with that id.

`POST /api/agents/captures?name=<file name>&caption=<text>&step=<step text>` adds a capture to the live run that holds the sending process (§ Captures). The body is the file, and `Content-Type` is `image/png`, `image/jpeg`, `image/gif` or `image/webp`:

| Case | Status | Body |
| --- | --- | --- |
| Stored | 201 | `{"id": "p.3f9c1d0a7b2e4c55", "run": "claude:26e3…", "node": "step:2"}` |
| The same bytes were posted to this run before | 200 | The stored capture's `{"id", "run", "node"}` |
| `name` missing, or longer than 120 characters | 400 | `name required` |
| Another `Content-Type`, or the body's first bytes do not match it | 415 | `png, jpeg, gif or webp only` |
| Body above 20 MiB; checked before the sender | 413 | |
| The sender is inside no live run | 403 | As for `POST /api/agents/map` |

`POST /api/agents/{id}/captures` takes the same request for a named run, and requires the sender to be inside it (as for `POST /api/agents/{id}/map`).

## Open and resume

```mermaid
sequenceDiagram
  autonumber
  actor U as Operator
  box rgba(37,99,235,0.15) gctrl
    participant P as Agents page
    participant K as driver-agents
    participant M as mac-comm
  end
  box rgba(156,163,175,0.15) macOS
    participant I as iTerm2
  end
  U->>P: click card
  P->>K: POST /api/agents/{id}/open
  K->>K: refresh liveness (ps)
  alt live
    K->>M: focus_tty(tty)
    M->>I: select the session whose tty matches
  else not live
    K->>K: validate id and cwd
    K->>M: launch(command)
    M->>I: new tab, write text command
  end
  K-->>P: action
```

1. The launch command MUST invoke the fixed resume argv for its harness after changing directory and activating the environment (see `kernel/crates/gctrl-mac-comm/src/launch.rs::shell_command`):

   | Harness | Resume argv |
   | --- | --- |
   | Claude Code | `claude --resume <id>` |
   | Codex | `codex resume -c tui.resume_cwd=current <id>` |
   | Hermes Agent | `hermes --resume <id>` |
   | Pi | `pi --session <id>` |
   | Antigravity | `agy --conversation <id>` |

2. `<id>` matches `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$`: it starts with a letter or digit, so an id read from a harness store never becomes a flag. A run whose id fails has no `resume_command`, Open returns 400, and gather skips it (`invalid_id`) before stopping it. Every argv token, `<id>` included, matches `^[A-Za-z0-9._=:/@+-]{1,128}$`. `<cwd>` passes the mac-comm `cwd` validator, which excludes `'`, so single quotes are safe.
3. AppleScript receives the command as an `argv` item and never concatenates it into script text.
4. `write text` MUST type into the tab's interactive login shell so user shell functions and aliases apply. After `cd`, the command MUST apply `direnv export bash` when direnv is available, before invoking the harness. Failed environment activation MUST prevent launch. This applies the project's `CLAUDE_CONFIG_DIR` before a Bash prompt hook runs.
5. Claude keys transcripts by cwd slug and cannot resume from another directory. When `cwd_exists` is false, the board disables Resume.
6. Open re-probes liveness before it acts, and debounces launches of one run for 5 s. A run that is open in any terminal is focused, never launched a second time.

## Gather into a Space

The operator selects runs on the board, picks a Space, and confirms. The board switches to the Space, then calls the gather route. A new window opens on the active Space, so the window lands on the chosen Space.

```mermaid
sequenceDiagram
  autonumber
  actor U as Operator
  box rgba(37,99,235,0.15) gctrl
    participant P as Agents page
    participant D as driver-macos
    participant K as driver-agents
    participant M as mac-comm
  end
  box rgba(156,163,175,0.15) macOS
    participant I as iTerm2
  end
  U->>P: select runs, pick Space, Gather
  P->>D: POST /api/macos/spaces/{id}/switch
  D-->>P: 204 once the Space is active
  P->>K: POST /api/agents/gather
  K->>K: refresh liveness (ps)
  K->>M: open_window(first resumable run)
  M->>I: create window, write text
  loop each idle run
    K->>K: SIGTERM, wait up to 5 s for exit
    K->>M: open_tab_in_window(window, command)
    opt close_old and only a shell is left on the old tty
      K->>M: close_tty(old tty)
    end
  end
  K-->>P: items (busy runs queued)
  rect rgba(217,119,6,0.15)
    loop every 3 s, up to 4 h, per queued run
      K->>K: refresh; when idle, SIGTERM and wait
      K->>M: open_tab_in_window(window, command)
    end
  end
```

1. The board omits the switch when the chosen Space is the current one. A switch failure aborts the gather: 403 means gctrld lacks Accessibility, 501 means the Mission Control shortcuts are off.
2. Runs are planned from a fresh refresh:
   1. Not live, cwd present: resume.
   2. Live with `status = idle`: stop, then resume.
   3. Live with `status = busy` or `unknown`: queue.
   4. Live with no tty, cwd gone, an open or gather operation in progress, a launch within the 5 s debounce, or unknown id: skip.
3. The window opens before any process is stopped. It opens with the first directly resumable run's command; when there is none, the first run moved into it, stopped or queued, reuses the window's initial shell.
4. Stopping sends SIGTERM to the run's pid after checking the pid is still on the run's tty, then waits up to 5 s for it to exit. A run that does not exit is skipped (`did_not_exit`). Every harness writes each message as it completes, so an idle run's conversation is on disk.
5. With `close_old`, the pane a stopped run leaves behind is closed only when every process on its tty is a shell or `login`.
6. A queued run is checked every 3 s. When its turn ends it is stopped and resumed in the gather window. When that window is gone, it resumes in a new window. It leaves the queue when moved, when it disappears, when `DELETE /api/agents/{id}/gather` cancels it, or after 4 h.
7. At most 32 runs move per gather.
8. Open and gather MUST atomically claim each run before terminal side effects. One claim MUST own both immediate and queued work until completion or failure. Cancelling queued work MUST prevent another owner until the cancelled worker exits. Disconnecting an HTTP caller MUST retain ownership until its terminal operation finishes.

## Start a run

The New agent page starts a harness in a project with a first prompt. The kernel opens a new iTerm2 window on the active Space, changes to the project's checkout, and runs the harness with the prompt as its first message. The prompt reaches the harness through a file, never through the command text.

```mermaid
sequenceDiagram
  autonumber
  actor U as Operator
  box rgba(37,99,235,0.15) gctrl
    participant P as New agent page
    participant K as driver-agents
    participant M as mac-comm
  end
  box rgba(156,163,175,0.15) macOS
    participant I as iTerm2
  end
  U->>P: pick project and agent, type prompt, Start
  P->>K: POST /api/agents
  K->>K: refresh index, find the project's checkout
  K->>K: write prompt file (mode 0600)
  K->>M: open_window(command)
  M->>I: create window on the active Space, write text command
  I->>I: login shell reads the file into the harness's last argument
  K-->>P: launched, command
```

1. A project is a `project_key` whose newest run with a checkout (§ Project key rule 7) has that checkout on disk. The directory is that checkout. A key with no such run is not listed. Projects are ordered by their newest run's `updated_at`, headless and stale runs included.
2. The start argv is fixed per harness:

   | Harness | Command |
   | --- | --- |
   | Claude Code | `claude -- "$(command cat '<file>')"` |
   | Codex | `codex -- "$(command cat '<file>')"` |
   | Hermes Agent | None: its CLI takes a prompt only in one-shot mode (`-z`, `chat -q`) |
   | Pi | None |
   | Antigravity | None: `agy -i` takes the prompt as its own value, so the `--` the launcher writes before it would be read as the prompt |

   With an empty prompt the command is the bare harness name.
3. The kernel must not put prompt text in the command. It writes the trimmed prompt to `prompt-<random>.txt` under `<data dir>/gctrl/agent-prompts/` (`~/Library/Application Support` on macOS), file mode 0600, directory mode 0700. A command substitution inside double quotes is one word and is not expanded again, so `$`, quotes, backticks and newlines reach the harness unchanged. `--` ends option parsing, so a prompt that starts with `-` is not read as a flag. The file path passes the mac-comm `cwd` validator.
4. A start deletes prompt files older than 7 days. A start whose window fails to open deletes its own file.
5. The command follows § Open and resume rules 2 to 4: validated argv, AppleScript `argv` item, the tab's login shell, direnv before the harness.
6. The window opens on the active Space, like a gather window. The new run shows on the board once the harness writes its first transcript entry.

## Adding a harness

1. Add a `Harness` variant with its run-id prefix, resume argv and, when its CLI takes a first prompt in an interactive session, start argv (`model.rs`).
2. Add an adapter that implements `Adapter::scan` and returns one `RunRecord` per run (`adapter.rs` is the contract). An adapter without a live registry attributes processes with `adapter::match_processes`.
3. Register the adapter in `Paths::adapters` with its store path and, when the harness has one, its environment override.
4. Add the harness mark to the board card.

## Board page

1. Route `/agents` in the gctrl-board SPA, with a nav entry. The desktop app renders the same board as a native view ([gctrl-desktop-gpui.md § Views](gctrl-desktop-gpui.md#views)).
2. Columns: Needs you, Running, Idle, Resumable, Done (collapsed). Swimlanes: one per `project_key`, sorted by the most urgent column, then by `updated_at`. A lane with no live run collapses to one summary line. Columns keep a 220 px minimum width, and the board scrolls horizontally when they do not fit.
   Under each lane header, one line links the project's latest PRs, issues and reports: the GitHub refs and reports of its runs' maps plus each run's PR, one entry per URL at its newest time, newest first. Stale runs contribute none. The line shows four with their state (`open`, `merged`, `2 unanswered`); **+N more** expands the full list with titles and times. A report links only to an `https://` page.
3. Header toggles: **Show headless** and **Show stale (7d+)**. Both are off by default and map to the query parameters.
   **Projects** is a multi-select of the swimlanes to show: one checkbox per project with its run count and a live mark, a text filter, **All**, **None**, **Live only** (projects with a live run), and **only** per project. The page stores the hidden projects in `localStorage` (`gctrl.agents.hiddenProjects`), so a new project shows by default. Column counts and the run total count only shown projects.
4. A card identifies the run by what it is working on:
   1. Top row: a harness mark (CC, CX, HM, PI, AG) and `name [worktree]`. A run with no name shows `agent-<harness>` (`agent-claudecode`, `agent-codex`, `agent-hermes`, `agent-pi`, `agent-antigravity`), dimmed.
   2. The goal, up to two lines. With no goal, the title.
   3. Where the work stands: a `blocked`, `handoff` or `done` chip, then the current step (else the summary) and `steps_done/steps_total`.
   4. Bottom row: the branch, the relative `updated_at`, cost or tokens, and a PR chip. A run in `gather_queue` shows **waiting to move**.
   5. The last prompt appears only in the hover tooltip, with the goal, summary, cwd and resume command.
5. **iTerm2 ↗** and the pane's terminal button call `POST /api/agents/{id}/open`, and a toast shows the result. The page polls every 5 s.
6. A click on a card slides the **session-map pane** in at the right edge, beside the board: the board narrows to make room and the pane covers no card. The pane shows the goal (📌 when set with `/goal`, ⏸ with the reason while paused), status chip and summary, hand-offs grouped by recipient (operator first, `\N` or `→`), a progress bar and the step list, GitHub refs as links, reports, and the run's cwd, last prompt, model, usage, process and map source. **Go to iTerm2** (live) or **Resume in iTerm2** opens the terminal, **Copy map** copies the map as text in the mod's brief format, and Escape closes the pane. The pane re-reads `GET /api/agents/{id}` on every list poll.
   On a live run, each numbered hand-off row has **Approve**, which MUST call `POST /api/agents/{id}/approve` with the row's `n` and complete displayed row as `expected`. It is disabled while the run is mid-turn, and the row shows **sent ✓** once the line is typed. Selecting another run MUST reset the pane's map and approval state.
7. Each card's **iTerm2 ↗** button focuses the live pane or resumes the run, without opening the session-map pane.
8. **Select** switches the page to select mode: a click toggles a card's selection. **Gather N into a Space…** opens a dialog with the user desktops from `GET /api/macos/spaces` (the current one preselected), a preview of how each run moves, and **Close the panes they leave behind** (on by default).
9. **Session search** (desktop app). The **Search** button sits at the right of the toolbar, beside the Projects filter. Search, ⌘K, ⌘F, or a printable key typed on the board opens a search box over the board, seeded with that key. A key typed into the Projects filter stays in the filter.
   1. The search covers every run in the index, stale and headless included, whatever the toggles and Projects show. It lists the board's runs at once and, unless both toggles are on, adds the rest from `GET /api/agents?include_headless=true&include_stale=true`. When that call fails, it searches the board's runs and says so.
   2. A run matches when every word of the query occurs, case-insensitively, in one of its texts: name, title, goal, summary, current step, last prompt, project, worktree, branch, cwd, PR and refs (repo, number, title, URL, report slug), model, harness, or id.
   3. Each word scores the best text it occurs in, by weight: name and title 8; goal 6; worktree, branch and project 5; summary, step and last prompt 3; PR and refs, and cwd 2; model, harness and id 1. The weight is tripled at the start of the text and doubled at the start of a word. Runs sort by total score, then by column urgency, then by `updated_at`, newest first. An empty query lists every run by column urgency, then by `updated_at`, newest first.
   4. At most 50 results show, with the match count. A result shows the harness mark, `name [worktree]`, project and branch, the column and relative `updated_at`, `stale` or `headless` when set, and the goal (else the title). When a word matched a text the result does not show, a third line shows that text, labelled, cut to 120 characters around the first match. Matches are highlighted.
   5. ↑ and ↓ move the selection. ↩ or a click calls `POST /api/agents/{id}/open`, as **iTerm2 ↗** does. ⇧↩ or a shift-click opens the run in the session-map pane; a run the board does not list shows from the pane's `GET /api/agents/{id}`. Escape closes the search.

10. Route `/agents/new`, with a **New agent** nav entry, starts a run (§ Start a run). The left column lists `GET /api/agents/projects` with each project's key, checkout, live count and last activity, under a filter that matches every typed word against key or checkout. ↑ and ↓ move the selection; Enter moves focus to the prompt. The right column picks the agent from `harnesses` and holds the prompt. **Start in iTerm2** or ⌘↩ calls `POST /api/agents` and shows the result as a toast. On success the prompt clears, and the page stores the project and agent in `localStorage` (`gctrl.agents.lastStart`) as the next default. On failure the prompt stays.

11. **Board**, **Network** and **Tasks** (desktop app) switch the `/agents` page between the board and two graph views. The app stores the choice with the hidden projects.
    1. **Network** draws § Agent network: run nodes coloured by column and labelled `name [worktree]` with the project, agent nodes in grey, `message` edges in sky and `handoff` edges in amber, as arrows whose width grows with `count`. Nodes of hidden projects are left out. **Last 7 days** (default) or **All time** filters edges by `last_at`, and a node that no shown edge touches is left out. Hovering an edge shows its kind, count, last time and summary. A click on a run node shows it in the session-map pane; a double-click calls `POST /api/agents/{id}/open`. The view polls `GET /api/agents/graph` every 5 s.
    2. **Tasks** lists runs on the left, live first and then newest, under a filter that matches every typed word against name, title, goal, project and branch; ↑ and ↓ move the selection. The right side draws the selected run's task graph left to right: goal, steps in order, and each task, sub-agent and peer beside the step it started under. Nodes are coloured by status and edges by kind. A click on a node that carries `run` (a peer, or a hand-off to another run) selects that run; a click on a ref opens its URL. The session-map pane's **Task graph** button opens this view on its run. A step with detail `earlier plan` is drawn faded. The Projects filter is hidden on this view. The view polls `GET /api/agents/{id}/tasks` every 5 s.
       A node with captures shows a camera mark and their count. When the run has captures, a strip under the graph shows them as thumbnails, newest first, each with its label and node. A click on a node with captures (other than one that selects a run or opens a URL) limits the strip to that node, and a second click shows all of them again. A click on a thumbnail shows the capture full size over the graph, with its label, caption, node and time; ← and → step through the strip, and Escape closes it. GIFs play. The app fetches a capture from `GET /api/agents/{id}/captures/{capture}` the first time its thumbnail shows, and keeps the encoded bytes until the selected run changes. A thumbnail is decoded and downscaled to at most twice its displayed height, and a GIF's thumbnail shows its first frame. The viewer decodes a capture at full size only for the shown capture and its two neighbours in the strip, and releases the others when it moves or closes. The strip lays out only the thumbnails near its viewport, so a run with many captures fetches the ones in view. A capture that fails to load shows its error in place of the image and is not fetched again until the selection changes.
    3. Both graphs scroll in both directions and keep a node's position across polls while the graph's shape does not change. The network lays out each connected component on its own and packs the components into rows; a task-graph layer with more than 12 leaf nodes wraps into columns of 12.
    4. A failed poll keeps the last graph and shows the error; the Tasks graph clears only when the selection changes.

12. **Kanban** and **List** (desktop app) switch the board between its columns and a list with one row per run, so runs can be tracked the way an issue tracker tracks issues. The app stores the choice with the hidden projects.
    1. Tabs above the list filter it by column and show each count: **Open** (every column but Done; the default), **Needs you**, **Running**, **Idle**, **Resumable** and **Done**.
    2. A row shows its column as a coloured chip; the harness mark and `name [worktree]`, with the goal (else the title) under it; the project; where the work stands (a `blocked`, `handoff` or `done` chip, the current step, and `steps_done/steps_total` as a bar); the branch and the PR chip; cost or tokens; and the relative `updated_at`. A run in `gather_queue` shows **waiting to move**.
    3. Rows sort by column, most urgent first, then by `updated_at`, newest first. A click on the **Status**, **Project** or **Updated** header sorts by that field, and a second click reverses the order.
    4. The Projects filter, **Show headless** and **Show stale (7d+)** apply as on the board. A click on a row opens the session-map pane, as a click on a card does; ↑ and ↓ move the selection, and Enter opens the pane. A row's **iTerm2 ↗** works as a card's, and in select mode a click toggles the row for **Gather**.

## Agent network

The agent network shows which runs talk to or wait on which. A node is a run, or an agent a hand-off names. An edge is one of:

| `kind` | From | To | Source |
| --- | --- | --- | --- |
| `message` | The sending run | The receiving run | Messages (§ Terms) |
| `handoff` | The run whose map holds the row | The run or agent its `who` names | Open hand-off rows other than the operator's and the run's own |

Rules:

1. A message whose `msg_id` appears in both a sender and a receiver transcript connects those two runs.
2. A message seen only on the sending side resolves its recipient `uds:/…/<pid>.sock` to the receiving session of the messages to that socket that both sides recorded, when they all name one session; else through the live registry (`<config>/sessions/<pid>.json`). A message seen only on the receiving side resolves `origin.name` to the run with that name; the most recently updated one wins when several share it. A message that resolves neither way counts in `unresolved`.
3. A hand-off `who` resolves, case-insensitively and without a leading `@`, a trailing ` [<ref>]` and a trailing ` session`, to the run whose `name` equals it, the most recently updated one when several do. A `who` that names no run becomes the agent node `who:<who>`. A `who` that names the operator or the run itself (`operator`, `me`, `you`, `user`, `human`, `self`, `this session`, or any text containing `(this session)`) makes no edge.
4. Edges aggregate per `from`, `to` and `kind`: `count`, `first_at`, `last_at`, and `summary`, the newest message's `SendMessage` `summary` (else its body), or the newest hand-off's action, cut to 120 characters.
5. The driver scans every top-level Claude Code transcript in full for lines that contain `"SendMessage"` or `"msg_id"`, from the byte offset its last scan reached. The first `GET /api/agents/graph` starts the first scan on a background thread; later requests rescan files that grew, at most once per 2 s.

## Task graph

A run's task graph comes from its session map and, for Claude Code, its transcript.

| `kind` | Node | Source | `status` |
| --- | --- | --- | --- |
| `goal` | The run's goal, else its title | Session map | Map `status` |
| `step` | One step, `step:<n>`, numbered from 1 in the order the steps first appear | Session-map updates in the transcript, then the current map | The current map's status when it lists the step, else the last status an update gave it (with `detail` "earlier plan") |
| `task` | One task, `task:<task id>` | `TaskCreate` results (`task.id`, `subject`, `description`); `TaskUpdate` inputs (`status`, `addBlockedBy`, `addBlocks`) | The newest `TaskUpdate` status, else `pending` |
| `subagent` | One sub-agent, `agent:<agentId>`, else `agent:<tool_use_id>` until the result arrives | `Agent` tool calls (`description`, `subagent_type`) and their results (`status`, `agentId`, `totalDurationMs`, `totalTokens`) | The result's `status`; with no result, `running` on a live run, else `unknown` |
| `peer` | A run this run sent messages to, `peer:<run id>` | Messages (§ Terms) | — |
| `handoff` | One open hand-off row, `handoff:<n>`, else `handoff:<position>`; `run` is the run its `who` names (§ Agent network rule 3) | Session map | The row's type |
| `ref` | One GitHub ref or report, `ref:<url>`, else `ref:<slug>` | Session map | The ref's state |

Edges:

1. `step`: the goal to each step. `next`: each step to the one after it. A step is any step text a session-map update listed, in order of first appearance, followed by steps of the current map that no update listed, in map order. A step the current map no longer lists appears only when a task, sub-agent or peer hangs from it, so a reworded plan leaves no duplicates.
2. `blocks`: task A to task B when B is blocked by A.
3. `spawned` (sub-agent), `message` (peer) and an edge of kind `task` (a task with no blocker): from the current step when the call was made: the step the last session-map update before the call showed `in_progress`, else its first `pending` step, else the goal. A step's `at` and `done_at` are the times the transcript's session-map updates first show it `in_progress` and `completed`; steps match by text.
4. `handoff` and `ref`: the goal to the row or ref.

At most 200 tasks and 200 sub-agents are kept, the newest; `truncated` counts the rest. The driver parses a run's transcript in full for lines that contain `"TaskCreate"`, `"TaskUpdate"`, `"name":"Agent"`, `"agentId"`, `"SendMessage"` or `session-map__update`, from the byte offset its last parse reached. Codex, Hermes and Pi runs have goal, steps, hand-offs and refs from their map.

## Captures

A capture is an image a run produced while it worked. The task graph lists each one with the node it belongs to.

| `source` | A capture is | `label` |
| --- | --- | --- |
| `transcript` | An `image` block in a `tool_result` of the run's Claude Code transcript or of one of its sub-agent transcripts (`<session>/subagents/agent-<agentId>.jsonl`), other than a `Read` of a `.pdf`. Screenshots from Claude in Chrome and computer use, and image files the run read, arrive this way. | `Read`: the file name. Else the tool name without its `mcp__<server>__` prefix, then the input's `action` when it has one (`computer screenshot`) |
| `posted` | A file sent to `POST /api/agents/captures` or `POST /api/agents/{id}/captures`, for an image the transcript does not carry: a GIF recording, a screenshot taken from the shell, a capture from a Codex, Hermes or Pi run | The `name` parameter |

1. A capture in a sub-agent transcript belongs to that sub-agent's node, `agent:<agentId>`. Another transcript capture belongs to the step that was current when its tool result was recorded, by § Task graph edge rule 3. A posted capture belongs to the step whose text equals its `step` parameter once both have runs of whitespace collapsed to one space and are cut to 200 characters, else to the run's current step when it was posted (`progress.current_step`). A capture whose node is not in the graph belongs to the goal.
2. Ids stay the same across polls. A transcript capture is `t.<file>.<offset>.<n>`: `<file>` is `main` or the sub-agent's agentId, `<offset>` is the byte offset of its line in that file, and `<n>` is the image's position among the line's images, from 0. A posted capture is `p.<hash>`, the first 16 hex digits of the file's SHA-256.
3. The graph keeps the newest 300 captures; `truncated.captures` counts the rest.
4. The parser keeps each transcript capture's position, not its image. `GET /api/agents/{id}/captures/{capture}` reads the line again and decodes the image. The driver parses each listed sub-agent transcript for lines that contain `"type":"image"`, `"name":"Read"` or `"name":"mcp__` (the calls that name an image), from the byte offset its last parse reached, and parses the main transcript for the same lines in the pass that builds the rest of the graph.
5. The kernel stores a posted file as `<data dir>/gctrl/agent-captures/<harness prefix>-<native id>/<hash>.<ext>`, with one line per capture (`id`, `name`, `caption`, `step`, `media_type`, `bytes`, `at`) in `index.jsonl` beside it. Files have mode 0600 and directories 0700. The kernel deletes a posted capture 30 days after it was posted. `caption` and `step` are cut to 300 characters.

## Privacy

1. `/api/agents/*` is served only by the local kernel. The gctrl-board Cloudflare Worker does not proxy it, so prompts and paths stay on the machine.
2. First prompts are files readable only by the user, deleted 7 days after they are written.
3. Captures show whatever was on screen. Posted captures are files readable only by the user, and the app keeps fetched captures in memory only.
4. The kernel's host-allowlist middleware limits every route to loopback Host headers, and every `/api/agents/*` route requires the kernel API token ([shell/components.md § Authentication](../../implementation/shell/components.md#authentication)).
