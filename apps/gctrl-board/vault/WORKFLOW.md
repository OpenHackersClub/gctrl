# gctrl-board — Workflow

How work flows through gctrl-board, from issue creation to completion.

## Issue Lifecycle (Kanban)

Follows the [issue lifecycle spec](vault/specs/workflows/issue-lifecycle.md).

```
backlog → todo → in_progress → in_review → done
                                              ↑
              any non-terminal ──────→ cancelled
```

### Transition Rules

| From | To | Required |
|------|----|----------|
| backlog | todo | — |
| todo | in_progress | At least one acceptance criterion (planned) |
| in_progress | in_review | Linked PR (planned) |
| in_review | done | — |
| any non-terminal | cancelled | — |
| done, cancelled | (nothing) | Terminal — no further transitions |

Transitions are validated at the Rust storage layer. Invalid transitions return an error.

### Auto-Transitions

| Trigger | Transition |
|---------|-----------|
| Agent session starts referencing issue key | Link session; if `todo`, move to `in_progress` |
| PR opened referencing issue key | Move to `in_review` |
| PR merged | Move to `done` |
| All blockers resolved | Move blocked issue to `todo` |
| Agent hands off work (review / pause / completion) | Post `## Agent: <name>` comment on the Issue — see [pr-review.md § Agent Handoff via Issue Comments](vault/specs/workflows/pr-review.md#agent-handoff-via-issue-comments) |

## Agent Dispatch Flow

See [product-cycle.md](vault/specs/workflows/product-cycle.md) for the full cycle spec.

```mermaid
sequenceDiagram
    participant Human
    participant Agent as Agent (Claude Code)
    participant CLI as gctrl board
    participant Kernel as Kernel (Storage + Telemetry)

    Note over Human,Agent: --- Plan Phase ---
    Human->>CLI: gctrl cycle start --goals "Fix auth"
    Agent->>Agent: Read PRD + ROADMAP.md + backlog
    Agent->>CLI: Post plan (task breakdown, questions)
    Human->>Agent: Clarifications, scope adjustments
    Human->>CLI: Sign off (approve plan)

    Note over Human,Agent: --- Iteration Phase ---
    Agent->>CLI: gctrl board move BACK-1 todo
    Note over Kernel: Orchestrator picks up eligible issue
    Kernel->>Agent: Dispatch session with issue context

    Agent->>Kernel: OTel spans referencing BACK-1
    Kernel->>Kernel: Auto-link session, accumulate cost

    Agent->>Agent: Self-verify (tests, Playwright demos)
    Agent->>CLI: Open PR with delivery package
    Kernel->>Kernel: Auto-transition to in_review

    Note over Human,Agent: --- Show & Tell Phase ---
    Agent->>CLI: Post delivery report + updated ROADMAP.md
    Note over CLI: Demos, test results, coverage, roadmap diff
    Human->>CLI: Review evidence, merge or request changes
    Human->>CLI: Approve roadmap, set next cycle goals
```

## CLI Commands

| Command | Description |
|---------|-------------|
| `gctrl board create-project <name> <key>` | Create a project (e.g. Backend, BACK) |
| `gctrl board projects` | List projects |
| `gctrl board create <project> <title>` | Create an issue (auto-generates BACK-1 ID) |
| `gctrl board list [--project X] [--status X]` | List issues with filters |
| `gctrl board show <id>` | Show issue details, events, comments, sessions |
| `gctrl board move <id> <status>` | Move issue (validates transitions) |
| `gctrl board assign <id> <name> [--type agent]` | Assign to human or agent |
| `gctrl board comment <id> <body>` | Add a comment |

## HTTP API

| Method | Route | Description |
|--------|-------|-------------|
| GET/POST | `/api/board/projects` | List/create projects |
| GET/POST | `/api/board/issues` | List/create issues |
| GET | `/api/board/issues/{id}` | Get issue |
| POST | `/api/board/issues/{id}/move` | Move issue (validated) |
| POST | `/api/board/issues/{id}/assign` | Assign issue |
| POST | `/api/board/issues/{id}/comment` | Add comment |
| GET | `/api/board/issues/{id}/events` | List events |
| GET | `/api/board/issues/{id}/comments` | List comments |
| POST | `/api/board/issues/{id}/link-session` | Link session + cost |

## Project Keys

| Project | Key | Description |
|---------|-----|-------------|
| Backend | BACK | Kernel, storage, CLI, HTTP API |
| Board | BOARD | gctrl-board application itself |
| Infra | INFRA | CI/CD, deployment, cloud sync |

## Agent Personas for Board Work

| Persona | Capabilities | Typical Issues |
|---------|-------------|----------------|
| `claude-code` | read, write, bash, dispatch | Feature implementation, bug fixes |
| `reviewer-bot` | read, comment | Code review, spec review |
| `docs-bot` | read, write | Documentation updates, spec maintenance |

## Deployment

### Architecture

The board deploys as a Cloudflare Worker that serves both the SPA frontend (static assets) and the D1-backed API from a single origin. The frontend uses relative paths (`/api/board/...`), so no kernel API URL configuration is needed — the Worker IS the API.

```
Browser → Cloudflare Worker (gctrl-board)
              ├── /api/*  → D1 database (board state)
              └── /*      → Static assets (Vite SPA)
```

### Environments

| Environment | Worker name | D1 database | Trigger |
|-------------|-------------|-------------|---------|
| **Production** | `gctrl-board` | `gctrl-board-db` | Merge to `main` (auto) or manual dispatch |
| **Preview** | `gctrl-board-preview` | `gctrl-board-preview-db` | PR touching `apps/gctrl-board/**` |

### Local development

```sh
# SPA dev server with hot reload (proxies /api/* to kernel on :4318 and adds
# the kernel API token on the server side; see web/dev-kernel-auth.ts)
pnpm dev

# Or use Wrangler for local Worker + D1 (closer to production)
wrangler dev
```

`wrangler.toml` holds local placeholders for the D1 ids and the Access settings; `wrangler dev` and the Workers tests run on them, against a local D1. Local dev serves `/api/*` without Access when `.dev.vars` sets `ALLOW_ANONYMOUS=true`.

### Manual deploy

`pnpm deploy` and `pnpm deploy:preview` first write `wrangler.deploy.toml` (git-ignored) with `scripts/wrangler-deploy-config.sh`, from the same variables CI uses ([deployment.md § Required secrets and variables](../../../vault/specs/implementation/apps/deployment.md#required-secrets-and-variables)). Other commands that reach the account take `--config wrangler.deploy.toml`.

```sh
# Production: CF_ACCESS_TEAM_DOMAIN, BOARD_ACCESS_AUD, BOARD_D1_DATABASE_ID
pnpm deploy

# Preview: CF_ACCESS_TEAM_DOMAIN, BOARD_PREVIEW_ACCESS_AUD, BOARD_PREVIEW_D1_DATABASE_ID
pnpm deploy:preview
```

### CI/CD

- **PR opened/updated** → `deploy.yml` preview job builds web assets and deploys to `gctrl-board-preview` Worker. Preview URL is posted as a PR comment.
- **Merge to main** → CI passes for the push → `deploy.yml` production job deploys that commit to `gctrl-board` Worker with post-deploy health check.
- **Manual dispatch from `main`** → `deploy.yml` builds from scratch and deploys to production.

### Required secrets and variables (GitHub Actions)

See [deployment.md § Required secrets and variables](../../../vault/specs/implementation/apps/deployment.md#required-secrets-and-variables).

### D1 migrations

Migrations live in `migrations/` and are applied automatically by `wrangler deploy`. To create a new migration:

```sh
wrangler d1 migrations create gctrl-board-db "<description>"
```

## Markdown Directory Convention

Issues are authored as plain markdown files in an **external vault directory** (Obsidian-mountable, decoupled from git). The kernel daemon runs a file watcher that imports new/modified `*.md` files into the local DuckDB `board_*` tables (content-hash deduped).

The vault path is resolved in this order:
1. `--board-dir <path>` CLI flag
2. `GCTRL_BOARD_DIR` env var (preferred — set in the operator's shell env so both gctrl-desktop's bundled sidecar and CLI `gctrld serve` invocations inherit it)
3. `./gctrl/` in the daemon's cwd (legacy in-repo fallback)

Reference layout:

```
~/workspaces/ohc/vault-gctrl/   # External vault — Obsidian opens this folder
└── BOARD/                      # Subdirectory name = project key (uppercased)
    ├── BOARD-1.md              #   filename stem must match issue key
    └── BOARD-2.md
```

The in-repo `apps/gctrl-board/vault/BOARD/` is gitignored — operational issue data is no longer tracked in source control. `apps/gctrl-board/vault/specs/` stays in the repo (project specs, not operational data).

INBOX records follow the same convention under the same vault root (e.g. `~/workspaces/ohc/vault-gctrl/INBOX/`).

Rules:

- Each subdirectory is a project key. The watcher auto-creates the `board_projects` row on first import if it doesn't exist.
- Each `*.md` file is one issue. The filename stem (e.g. `BOARD-1`) must match the issue key in YAML frontmatter.
- Imports are idempotent — `content_hash` (SHA-256 of file content) is stored on `board_issues`; unchanged files are skipped.
- The watcher is **local-only**. Markdown files are not bidirectionally synced to D1 — they hydrate the daemon's local DuckDB, which the web UI/CLI then consumes via `/api/board/*`.

## Code Location

| Component | Path |
|-----------|------|
| Effect-TS schemas | `apps/gctrl-board/src/schema/` |
| Effect-TS services | `apps/gctrl-board/src/services/` |
| Effect-TS adapters | `apps/gctrl-board/src/adapters/` |
| Rust storage (DuckDB) | `crates/gctrl-storage/src/duckdb_store.rs` (board methods) |
| Rust HTTP routes | `crates/gctrl-otel/src/receiver.rs` (board handlers) |
| Rust CLI commands | `crates/gctrl-cli/src/commands/board.rs` |
| DuckDB table DDL | `crates/gctrl-storage/src/schema.rs` (`board_*` tables) |
| Domain types | `crates/gctrl-core/src/types.rs` (`BoardIssue`, `BoardProject`, etc.) |
| Architecture spec | `vault/specs/architecture/apps/gctrl-board.md` |
| Tracker spec | `vault/specs/architecture/apps/tracker.md` |
