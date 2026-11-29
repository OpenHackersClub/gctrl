# gctrl-inbox — Roadmap

> [!warning] Deprecated
> The inbox has no view. The board's `/inbox` routes and `gctrl://inbox/...` links open the agents board, whose **Needs you** column lists runs waiting on the operator ([agent-panel.md](../../../vault/specs/architecture/apps/agent-panel.md)). The kernel keeps `/api/inbox/*` and the `inbox_*` tables, and the agents board still reads pending requests from them. No inbox work is scheduled.

> Milestones and slice breakdown for gctrl-inbox. See [PRD.md](PRD.md) for the problem, goals, and message model; [WORKFLOW.md](WORKFLOW.md) for lifecycle and triage flows.

## M0: Capture & Triage — Deprecated

**Goal:** Agent requests-to-user reach the inbox in real time; the human can find and answer them with one click.

| Task | Description | Priority | Depends On | Issue |
|------|-------------|----------|------------|-------|
| Kernel inbox intake | `inbox_*` tables + `/api/inbox/*` routes on the kernel | P0 | — | Shipped |
| mac-comm focus driver | `gctrl://focus/...` deeplink + `/api/comm/focus` (see `vault/specs/architecture/kernel/mac-comm.md`) | P0 | Kernel inbox intake | Shipped (PR-1) |
| CC observe capture hook | `Notification` + `AskUserQuestion` hooks → fire-and-forget POST to `/api/inbox/messages` with `context.terminal` | P0 | Kernel inbox intake | [#215](https://github.com/OpenHackersClub/gctrl/issues/215) |
| Project grouping | Hook stamps git-derived `project_key`; web inbox gains project sections + filter | P1 | CC observe capture hook | [#220](https://github.com/OpenHackersClub/gctrl/issues/220) |
| CC blocking permission hook (act mode) | `PreToolUse` hook polls the inbox message; approve/deny from the inbox resumes/blocks Claude Code | P1 | CC observe capture hook, mac-comm focus driver | Dropped |
| Transcript enrichment | Kernel one-shot read of `payload.transcript_path` at message creation to enrich the inbox card | P2 | CC observe capture hook | Dropped |
| Desktop hook install | gctrl-desktop first-run copies `shell/hooks/*.sh` into `~/.local/share/gctrl/hooks/` | P2 | CC observe capture hook | Dropped |

**Done when:** a permission prompt in any Claude Code session appears in the inbox within a second, carries a working Focus deeplink, and stale prompts expire on their own.
