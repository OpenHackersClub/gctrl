# AGENTS.md

## Overview

GroundCtrl (gctrl) is a local-first operating system for human+agent teams. Follows the **Unix layered model**: a **Kernel** (Rust — telemetry, storage, guardrails, query, network, browser, sync; exposes HTTP API on `:4318`), a **Shell** (Effect-TS CLI — invokes kernel via HTTP, communicates with external tools like GitHub via direct REST API), **Native Applications & Utilities** (Effect-TS — board, eval, capacity), and **External Applications** (Linear, Plane, Notion, Phoenix — connected via drivers). DuckDB storage. Unix philosophy throughout; DDD for domain modeling.

**Dogfooding:** We use gctrl to build gctrl. gctrl's own issue tracking, agent dispatch, and PR workflow are defined in `vault/specs/gctrl/`. Opinionated product workflows (issue lifecycle, sprint cycle, PR review, PRD template) live in `apps/gctrl-board/vault/specs/workflows/`. Kernel-level orchestration and dispatch format are defined in `vault/specs/architecture/kernel/`. The telemetry, task tracking, guardrails, and CLI tools are exercised daily during development. If a feature isn't useful for building gctrl itself, question whether it belongs. Bugs found during dogfooding are the highest-priority fixes.

## Specs Table of Contents

The `vault/specs/` directory is the single source of truth for cross-cutting design (architecture, principles, glossary, gctrl PRD/WORKFLOW). App-specific specs live under `apps/{app}/vault/specs/`. Each file has a clear scope — put content in the right place.

### Glossary

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/glossary.md` | Term definitions | Canonical definitions for all domain terms (Task, Session, Issue, Span, User, Persona, AgentKind, Driver, etc.). When a term is used in specs, it MUST carry the meaning defined here. |

### Product & Strategy

> **PRD / ROADMAP / WORKFLOW always live in a vault.** For the kernel/repo: under `vault/specs/gctrl/`. For an app: under `apps/{app}/vault/`. Never at the top level of an app directory or anywhere outside a vault root. When recalling roadmap state, always look here first — and at the linked GitHub issues — never in agent memory.

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/gctrl/PRD.md` | Product requirements | Problem, goals, non-goals, use cases, success criteria. Does NOT carry PR sequencing — that lives in `ROADMAP.md`. Instantiates the [PRD template](apps/gctrl-board/vault/specs/workflows/prd-template.md). MUST NOT contain architecture or implementation details. |
| `vault/specs/gctrl/ROADMAP.md` | Slice plan | Milestone tables and slice rows — one row per slice with priority, dependencies, and an `Issue` column linking to GitHub. **PR sequencing lives here**, never in design-spec prose or agent memory. Instantiates the [roadmap template](apps/gctrl-board/vault/specs/workflows/roadmap-template.md). |
| `vault/specs/gctrl/WORKFLOW.md` | How work flows | gctrl kernel's active workflow: project keys, agent config, PR conventions. How a slice flows from roadmap row → issue → branch → PR → merge → release. The live dogfooding doc for kernel development. |

### Architecture & Boundaries

> **Convention:** Cross-cutting architecture and implementation specs for the kernel and shell live under `vault/specs/`. App-specific specs live under `apps/{app}/vault/specs/`. The workspace vault is Obsidian-mountable on its own; mounting it gives an agent the full kernel + shell design context. Mounting an app's vault gives that app's product + design context.

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/architecture/` | System structure | Unix layers (Kernel/Shell/Apps), hexagonal layout, data flow, OS layer guide (`os.md`). Subdirs: `kernel/` (orchestrator, scheduler, browser), `shell/` (CLI). App-specific architecture lives under `apps/{app}/specs/`. See `vault/specs/architecture/README.md` for index. MUST NOT dictate specific implementation patterns. |
| `vault/specs/principles.md` | Design invariants | Design principles, architectural invariants, crate ownership rules, Effect-TS invariants, testing invariants, git workflow. The "constitution" — rules that MUST NOT be violated. |
| `vault/specs/architecture/domain-model.md` | Types & schemas | Domain types, traits, storage schema (all SQL DDL), Effect-TS schemas, entity relationships. The "data dictionary." |
| `vault/specs/architecture/app-decoupling.md` | App ↔ kernel contract | Zero-duplication rule, port-based capability declarations, ejection (fork-and-rewire — no runtime override mechanism in v1), worked uebermensch example, reviewer boundary tests. |
| `vault/specs/architecture/app-install-protocol.md` | `gctrl-app.toml` manifest | Schema (capabilities / vault-mounts / schedules / secrets), capability registry, install / override / reload flow, `gctrl_app_installs` + `gctrl_app_bindings` storage tables. The operational counterpart to `app-decoupling.md`. |
| `vault/specs/gctrl/` | gctrl's own workflow | gctrl's PRD and WORKFLOW files. See "gctrl Kernel Workflow" section below. |

### Kernel Architecture — Orchestration & Dispatch

Kernel-level orchestration and the WORKFLOW.md file format are architecture specs, not application-level concerns. They MUST NOT be customized by applications.

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/architecture/kernel/orchestrator.md` | Orchestration state machine | Kernel-level dispatch, retry, reconciliation, agent-agnostic execution. Claim states, transition triggers, concurrency control, workspace management. |
| `vault/specs/architecture/kernel/workflow-format.md` | WORKFLOW.md file format | YAML frontmatter + prompt template file format for agent dispatch. |

### Application Workflows (`apps/gctrl-board/vault/specs/workflows/`)

Opinionated product workflows owned by gctrl-board. These define how work flows through the application — kanban lifecycle, sprint cycle, PR conventions, PRD format.

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `apps/gctrl-board/vault/specs/workflows/product-cycle.md` | Sprint cycle | Plan → iterate (agent-autonomous) → show & tell. Multiple iterations per cycle. Agent self-verification, autonomous fixes, suggestions. |
| `apps/gctrl-board/vault/specs/workflows/issue-lifecycle.md` | Kanban lifecycle | Statuses, transition rules, auto-transitions. |
| `apps/gctrl-board/vault/specs/workflows/pr-review.md` | PR review conventions | PR structure, review checklist, agent PR conventions, merge strategy. |
| `apps/gctrl-board/vault/specs/workflows/prd-template.md` | PRD template | Product requirements document template for gctrl-board projects. |
| `apps/gctrl-board/vault/specs/workflows/roadmap-template.md` | Roadmap template | Milestones, task breakdown, acceptance criteria, open questions — decoupled from the PRD. |

### Application Specs (`apps/{app-name}/`)

Every application MUST have its own directory under `apps/`. Product/roadmap/workflow docs MUST live **inside the app's vault** (`apps/{app}/vault/`), not at the top level of the app directory — the vault is the Obsidian-mountable surface, and these are first-class vault docs:

| File | Required | Content |
|------|----------|---------|
| `vault/PRD.md` | MUST | Product requirements — problem, goals, non-goals, use cases, success criteria. Does NOT contain PR sequencing. Instantiates the [PRD template](apps/gctrl-board/vault/specs/workflows/prd-template.md). |
| `vault/ROADMAP.md` | MUST | Milestone tables and slice rows. **PR sequencing lives here** — one row per slice with priority, dependencies, and an `Issue` column linking to GitHub. Instantiates the [roadmap template](apps/gctrl-board/vault/specs/workflows/roadmap-template.md). |
| `vault/WORKFLOW.md` | MUST | How a slice flows from roadmap row → issue → branch → PR → merge → release. Agent dispatch, personas, review conventions. |
| `vault/specs/` | SHOULD | Architecture, domain model, implementation specs — design decisions and end state, not slice plans. |
| `vault/{BOARD,INBOX,...}/` | MAY | Per-app operational data. Bare `[[slug]]` wikilinks allowed for issue/operational refs. |

```
apps/
├── gctrl-board/                # First application
│   └── vault/                  # Obsidian-mountable
│       ├── PRD.md              # Board product requirements (problem/goals)
│       ├── ROADMAP.md          # Board slice plan (issue links)
│       ├── WORKFLOW.md         # Board workflow (agent dispatch, review)
│       ├── specs/              # Board-specific design specs
│       └── BOARD/              # Board issues (BOARD-1.md, ...)
├── gctrl-inbox/                # Deprecated: no view; see its PRD
│   └── vault/
│       ├── PRD.md
│       ├── ROADMAP.md
│       ├── WORKFLOW.md
│       └── INBOX/              # Inbox messages
├── utils/                      # Repo-shipped skills (utility app)
│   └── skills/
└── …                           # Future apps follow the same shape
```

This separates each app's product context from the kernel specs and keeps everything under one Obsidian-mountable vault per app. Agents working on a specific app load that app's `vault/PRD.md`, `vault/ROADMAP.md`, and `vault/WORKFLOW.md` for context — not the entire `vault/specs/` tree.

All existing apps (`gctrl-board`, `gctrl-inbox`, `uebermensch`) ship with the vault-internal layout. New apps MUST follow the same shape — `gctrl app bootstrap` writes the trio inside `apps/<name>/vault/` automatically.

### gctrl Kernel Workflow (Dogfooding)

The kernel's product/roadmap/workflow trio lives in `vault/specs/gctrl/{PRD,ROADMAP,WORKFLOW}.md` — see the [Product & Strategy](#product--strategy) table above. The kernel is an app for this purpose: same convention, same vault rule. Apps follow the same shape under `apps/{app}/vault/`.

### Implementation Details

Detailed programming patterns, code examples, and how-to guides live under `vault/specs/implementation/`, organized by layer. These MAY change frequently as the codebase evolves.

| Directory / File | Scope | Content that belongs here |
|-----------------|-------|--------------------------|
| `vault/specs/implementation/kernel/` | Kernel implementation | Rust crate map, dependency graph, subsystem details (OTel, guardrails, context, proxy, sync, net, scheduler), kernel style guide, orchestrator, tracker. |
| `vault/specs/implementation/shell/` | Shell implementation | Effect-TS CLI (`@effect/cli`), KernelClient/GitHubClient adapters, kernel↔shell HTTP communication patterns. Includes `style.md` (shell-specific Effect-TS rules — `ExecError` for subprocesses, `Option.match` for optional args, no dynamic `require`). |
| `vault/specs/implementation/apps/` | Application implementation | Effect-TS package structure, gctrl-board details, app style guide (`style.md` — Bad/Good examples for tagged errors, Schema decode, no barrel re-exports), integration modes (sidecar, embedded). |
| `vault/specs/implementation/repo.md` | Monorepo structure | Nx + Cargo workspace setup, directory layout, cross-language orchestration. |
| `vault/specs/implementation/kernel/orchestrator.md` | Orchestration implementation | gctrl-orch Rust crate, agent adapters, retry constants, conformance testing. |

### Team

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/team/personas.md` | Agent personas | 7 specialist roles agents impersonate (Engineer, PM, UX, QA, DevSecOps, Security, Tech Lead). Prompt prefixes, review focus, multi-persona review rules. |

### Other

| Document | Scope | Content that belongs here |
|----------|-------|--------------------------|
| `vault/specs/architecture/kernel/browser.md` | Browser control | CDP daemon spec, ref system, tab management. |
| `vault/Request.md` | Deferred work | Gaps and open items by phase. |

## Invariants

> Quick reference. **Canonical rules with full context live in `vault/specs/principles.md`** — if anything below disagrees with `principles.md`, the latter wins. Sub-rules are not duplicated here; each entry cites where to read the full text.

1. **Dependencies flow inward.** Shell → Kernel → Domain, never reverse. (`principles.md` § Architectural Invariants #1)
2. **DuckDB is single-writer.** Daemon holds the lock; shell + apps go through the HTTP API. (§ Architectural Invariants #2)
3. **App tables are namespaced** — `board_*`, `eval_*`, `inbox_*`, `capacity_*`. (§ Architectural Invariants #3)
4. **Kernel makes no assumptions about apps; shell mediates all kernel access.** (§ Architectural Invariants #4–5)
5. **External tools go through kernel drivers (LKMs)** that implement kernel interface traits (`TrackerPort`, `ObservabilityExportPort`, `KnowledgeSourcePort`). Shell + apps MUST NOT hold secrets or call external APIs directly. (§ Design Principles #7; § os.md "Drivers")
6. **App ↔ kernel zero duplication.** Apps declare capability *requirements* (ports); the kernel provides capability *implementations* (drivers). An app MUST NOT ship in-app code that duplicates a kernel-provided capability — no second LLM transport when `driver-llm` exists, no second deliverer when `driver-telegram`/`driver-discord` exist, no app-specific kernel SQL tables when the vault + watcher already index app data. Ejection is **fork-and-rewire**: edit the app's single Layer module to call host-supplied implementations. v1 ships no runtime override mechanism. (`principles.md` § App ↔ Kernel Decoupling; full spec: `architecture/app-decoupling.md`; install protocol: `architecture/app-install-protocol.md`)
7. **Effect-TS hygiene** — no `._tag` access, no bare `new Error` in Effect contexts, no `as any` on external JSON, no `export *` barrels, no dynamic `require` inside Effect generators, no untyped `catchAll`, no mutable module state. Reviewer sweep: `rg -n 'new Error\(|Effect\.fail\(new Error|as any|: any\b|^export \*|require\(|\._tag\b' shell apps --type ts`. (§ Effect-TS Invariants #1–8; `implementation/{apps,shell}/style.md`)
8. **TDD is default** — failing test first, then implementation. Storage tests use `:memory:` DuckDB; HTTP tests use `axum::test::oneshot`; shell tests use mock `KernelClient`. (§ Testing Invariants #1–11)
9. **Every new public function MUST have a test.** (§ Testing Invariants #4)
10. **Git workflow** — feature branches only, no `--admin` merges, no force-push to main, no rebase of main. (§ Git Workflow #1–2; CLAUDE.md)
11. **Apps live under `apps/{app-name}/`** with `PRD.md`, `ROADMAP.md`, and `WORKFLOW.md` **inside the app's vault** (`apps/{app}/vault/`). The kernel/repo trio lives in `vault/specs/gctrl/`. PRD/ROADMAP/WORKFLOW are NEVER outside a vault root. (§ Specs Table of Contents below)

## Agent Conventions

Rules agents MUST follow when assisting in this repository. These govern *tool choice* (what command to reach for), not source-code structure — the Invariants above cover the latter.

1. **Package manager is `pnpm`, never `bun`.** Use `pnpm install`, `pnpm run test`, `pnpm run build`, `pnpm audit`. `bun` MUST NOT be used in commands, scripts, docs, or specs.

2. **Use the `gctrl` shell for CI / PR / issue / workflow operations.** Prefer `gctrl gh runs list`, `gctrl gh prs view`, `gctrl sessions`, etc. If the gctrl binary isn't on PATH, invoke via `node shell/gctrl-shell/dist/main.js ...` (kernel daemon on `:4318`). Bare `gh` is an acceptable fallback when the shell doesn't yet cover a command; third-party wrapper CLIs MUST NOT be substituted. Rationale: dogfooding — every external call must route through the kernel's driver HTTP API, which is the path the project is validating.

3. **Verify repo owner before using `--repo owner/name`.** Run `gh repo view --json nameWithOwner -q .nameWithOwner`, or omit `--repo` and let `gh` resolve from the checkout. MUST NOT construct `owner/repo` from the git user handle plus the local directory name — they are unrelated here (the git user is `debuggingfuture`; the repo is `OpenHackersClub/gctrl`).

4. **CI status — use `gh run list` / `gh run view`, not `gh pr checks`.** `gh pr checks` fails with "Resource not accessible by personal access token." For a PR branch: `gh run list --branch <branch>`.

## TDD Workflow

All new features MUST follow the red-green-refactor cycle. Write the test BEFORE the implementation.

### Adding a new kernel feature (Rust)

```
1. Write failing storage test     → cargo test -p gctrl-storage (RED)
2. Add types + DDL + CRUD method  → cargo test -p gctrl-storage (GREEN)
3. Write failing HTTP test        → cargo test -p gctrl-otel    (RED)
4. Add route + handler            → cargo test -p gctrl-otel    (GREEN)
5. Write failing shell test       → pnpm test                  (RED)
6. Add shell command              → pnpm test                  (GREEN)
7. Refactor                       → cargo test && pnpm test    (GREEN)
```

### Adding a new shell command (Effect-TS)

```
1. Write mock KernelClient test   → pnpm test                  (RED)
2. Add command + register         → pnpm test                  (GREEN)
3. Refactor                       → pnpm test                  (GREEN)
```

### Test patterns by layer

| Layer | Pattern | Example |
|-------|---------|---------|
| **Storage** | `DuckDbStore::open(":memory:")` | `test/duckdb_store.rs::test_inbox_message_crud` |
| **HTTP** | `test_app()` + `oneshot(req)` | `test/receiver.rs::test_inbox_create_message_and_get` |
| **Shell** | `createMockKernelClient()` + `Effect.runPromise` | `test/inbox.test.ts` |
| **App** | `vitest` + mock Layer | `test/board-service.test.ts` |

## Quick Reference

```sh
# Kernel (Rust)
cargo build                          # Build all kernel crates
cargo test                           # Tests across kernel crates
cargo test -p gctrl-storage           # Storage tests only
cargo test -p gctrl-otel              # HTTP endpoint tests only
cargo run -- serve                   # Start daemon on :4318

# Shell (Effect-TS CLI)
cd shell/gctrl-shell
pnpm install && pnpm run build       # Build CLI
pnpm run test                        # Shell tests (112 tests)

# Applications (Effect-TS)
cd apps/gctrl-board
pnpm install && pnpm run test        # Board tests (schema + services)

# Full verification
cargo test && cd shell/gctrl-shell && pnpm test && cd ../.. && npx biome lint shell/gctrl-shell/src/ apps/gctrl-board/src/
```

## Local Documentation

Before researching on the internet, check `vault/specs/` and crawled documentation:
- `<domain>/DOMAIN_CONTEXT_INDEX.md` for available external docs
- Always use mermaid for architecture diagrams

## Documentation Standards

1. **Numbered lists for all rules** (`vault/specs/` only). All lists of principles, constraints, invariants, conventions, and rules in `vault/specs/` documents MUST be numbered (1, 2, 3…), not bulleted. This enables precise cross-referencing (e.g., "see Invariant #3") and makes it clear when items are added or removed. App vaults (`apps/{app}/vault/`) MAY use bulleted lists where appropriate.

2. **Raw Markdown for cross-cutting specs** (`vault/specs/`). All `vault/specs/` documents MUST use standard CommonMark / GitHub-Flavored Markdown. Obsidian-specific syntax (wikilinks `[[...]]`, callouts `> [!note]`, empty-text links `[](url)`, block references `^block-id`) MUST NOT be used in `vault/specs/`. These files MUST render correctly in any Markdown viewer (e.g. on GitHub). App vaults (`apps/{app}/vault/`) MAY use Obsidian wikilinks for issue/operational refs (e.g. `[[BOARD-1]]`), since they are primarily consumed via Obsidian.

3. **Mermaid diagrams only — no ASCII art.** All diagrams in spec documents (`vault/specs/` and `apps/{app}/specs/` alike) MUST use Mermaid (```` ```mermaid ````). ASCII box-drawing diagrams (using `┌─┐│└`, `+--+|`, or similar characters) MUST NOT be used. Use Mermaid `flowchart` for component and flow diagrams, `sequenceDiagram` for sequence diagrams, and `graph` for dependency/data-flow diagrams. This ensures diagrams render in Obsidian, GitHub, and any Markdown viewer with Mermaid support.

4. **Instructive language (RFC 2119).** All spec documents (`vault/specs/` and `apps/{app}/specs/` alike) MUST use instructive RFC 2119 keywords:
   - **MUST** / **MUST NOT** — absolute requirement or prohibition
   - **SHOULD** / **SHOULD NOT** — recommended, with documented exceptions
   - **MAY** — truly optional

   Prefer direct imperatives ("Store timestamps as RFC3339 VARCHAR") over descriptive statements ("Timestamps are stored as RFC3339 VARCHAR").

## Writing Specs

Specs MUST be concise and verifiable. Working code and references to real examples are preferred over lengthy prose that drifts from reality.

1. **Code over prose.** When specifying an interface, type, or behavior, include the actual Rust trait, Effect-TS schema, SQL DDL, or Lean 4 definition. A 10-line code block is more precise than a paragraph of description. If the code exists in the codebase, reference the file path instead of duplicating it. **For state machines and transition rules, the architecture specs are the source of truth** — markdown files MUST reference them rather than duplicating transition diagrams.

2. **Reference real examples.** When describing a pattern (e.g., "how to add a CLI command"), point to an existing file that demonstrates it (e.g., "see `kernel/crates/gctrl-cli/src/commands/sessions.rs`"). A working example is the most trustworthy spec.

3. **Keep it short.** Each spec file SHOULD have a one-sentence summary at the top. Sections SHOULD be scannable — tables and code blocks over walls of text. If a section exceeds ~50 lines of prose, it probably needs to be split or replaced with code.

4. **Verifiable claims only.** Every MUST/SHOULD statement in a spec SHOULD be checkable — either by reading the code, running a test, or running `gctrl spec audit`. Avoid vague requirements ("handle errors appropriately") that cannot be verified.

5. **Specs track the code.** When the code changes, the spec MUST be updated in the same PR. Stale specs are worse than no specs — they mislead. If a spec section is no longer accurate, delete it rather than leaving it to drift.

6. **One fact, one place.** Each concept (type definition, transition rule, table schema) MUST live in exactly one spec file. Other files MUST cross-reference it, not duplicate it. See the Specs Table of Contents above for where each kind of content belongs.

7. **Deferred is fine, vague is not.** If a design decision is not yet made, mark it explicitly as `[deferred]` with a brief note on what needs to be decided. Do not paper over uncertainty with ambiguous language.
