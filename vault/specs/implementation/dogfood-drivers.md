# Dogfooding Plan — gh & wrangler Drivers

gctrl's invariant: **shell and CI never call external CLIs directly**. All
external tooling flows through a kernel driver (LKM) exposed over the kernel
HTTP API (`:4318`). This pins the driver surface the project depends on and
makes sure gctrl is its own first user.

## Current State (2026-04-17)

| Tool      | Shell surface                     | Kernel routes             | CI usage                                          |
|-----------|-----------------------------------|---------------------------|---------------------------------------------------|
| `gh`      | `gctrl gh {issues,prs,runs}`       | `/api/github/*` (read+create) | `.claude/hooks/pre-pr-check.sh` greps `gh pr create`; `deploy.yml` uses `actions/github-script` for PR comments |
| `wrangler`| *(none)*                          | *(none)*                  | `.github/workflows/deploy.yml` calls `pnpm exec wrangler d1 …` and `cloudflare/wrangler-action@v3` |
| `dotenvx` | npm scripts (`env:encrypt/decrypt/run`) | n/a (local secrets only) | not yet wired                                      |

## Generic Passthrough — `exec`

Both drivers expose a generic `POST /api/{driver}/exec` route backed by the
shared `cli_exec` helper in the kernel. The shell surfaces this as:

```
gctrl wrangler exec -- d1 execute my-db --env preview --remote --command "SELECT 1"
gctrl gh exec -- pr merge 42 --squash --delete-branch
```

Envelope: `{ stdout, stderr, exitCode, durationMs }`. HTTP is `200` whenever
the subprocess *ran* (even if it exited non-zero); `403` when the request is
refused (below) and nothing ran; `502` if the binary is missing; `504` when
the run exceeds 15 minutes and is killed. The shell writes stdout/stderr to
the parent process's streams and `process.exit(exitCode)` when non-zero, so it
behaves like a native wrapper.

This covers every other `gh` / `wrangler` subcommand — the typed routes below
are additive, providing structured JSON for programmatic callers and nicer CLI
output for common ops.

### Limits

The kernel holds the operator's GitHub and Cloudflare credentials, so the
passthrough limits what a request can make the CLI do. The rules live in
`kernel/crates/gctrl-otel/src/cli_exec.rs`.

| Limit | Rule |
|-------|------|
| Environment | Every `gh` / `wrangler` child, typed or passthrough, starts with a cleared environment. It gets `PATH`, `HOME`, locale, temp dir, TLS and proxy variables, plus the tool's own variables: `GH_*`, `GITHUB_TOKEN`, `GITHUB_ENTERPRISE_TOKEN` and `SSH_AUTH_SOCK` for `gh`; `CLOUDFLARE_*`, `WRANGLER_*` and `NODE_EXTRA_CA_CERTS` for `wrangler`. The daemon's other secrets never reach the child. |
| Credential output | `gh auth` except `gh auth status` without `--show-token`; `wrangler auth`; `wrangler login`. |
| Code that runs later | `gh alias set` / `import`; `gh extension install` / `upgrade` / `create`; `gh config set` for `editor`, `pager`, `browser` and `http_unix_socket`; `wrangler --config` naming anything other than `wrangler.toml`, `wrangler.json` or `wrangler.jsonc`. |
| Code that runs on the kernel host | `gh codespace`; `wrangler dev`, `wrangler pages dev`; `wrangler init`, `generate`, `create`, `setup`. |
| Files written to the kernel host | `gh release` / `run` / `attestation download`; `gh repo clone`, `--clone`; `gh gist clone`; `wrangler d1 export`; `wrangler r2 object get` without `--pipe`. |
| Path arguments | An argument (or the text after `=` or `@` in it) that resolves into a credential location is refused: any top-level hidden entry of the home directory (`~/.ssh`, `~/.config`, `~/.zshrc`) and `~/Library` outside iCloud Drive, `CloudStorage` and the desktop app's vault. `--body-file` paths elsewhere, including hidden directories inside a checkout, pass. |
| `cwd` | Optional. An existing absolute directory outside the credential locations. |

`gh api` and the other subcommands act on GitHub and Cloudflare with the
operator's credentials, exactly as the CLI does in a terminal; the kernel API
token is what keeps that surface to the operator's own clients.

## `gctrl gh` — Typed Gap Fill

Mirror the existing inline driver in `kernel/crates/gctrl-otel/src/receiver.rs`
(90-97, 1100-1256). Extract to a dedicated `gctrl-driver-github` crate once it
outgrows the receiver module.

Structured ops layered on top of the `exec` passthrough, in priority order:

1. **`gctrl gh prs create`** — `POST /api/github/prs` (delegates to `gh pr create`)
2. **`gctrl gh prs comment <#>`** — `POST /api/github/prs/{n}/comments`
3. **`gctrl gh prs diff <#>`** — `GET /api/github/prs/{n}/diff` (text/plain)
4. **`gctrl gh prs checks <#>`** — `GET /api/github/prs/{n}/checks`
5. **`gctrl gh prs merge <#>`** — `POST /api/github/prs/{n}/merge`
6. **`gctrl gh runs watch <id>`** — `GET /api/github/runs/{id}/watch` (SSE; polls `gh run view --json`)
7. **`gctrl gh issues comment <#>`** — `POST /api/github/issues/{n}/comments`
8. **`gctrl gh workflow dispatch`** — `POST /api/github/workflows/{file}/dispatches`

Each op gets: axum handler → shell command → schema decode → 1 happy-path test
(mock `KernelClient`) + 1 integration test (real `gh` against a fixture repo
when `CI_INTEGRATION=1`).

## `gctrl wrangler` — New Driver

New kernel surface under `/api/wrangler/*`, delegating to local `wrangler`
binary (already a root `devDependency`). Auth is resolved from the kernel
process environment (`CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`), which
dotenvx populates from the encrypted `.env.vault`.

Typed ops layered on top of the `exec` passthrough, scope for v0:

1. **`gctrl wrangler whoami`** — `GET /api/wrangler/whoami` (proves the pattern)
2. **`gctrl wrangler d1 execute`** — `POST /api/wrangler/d1/{db}/execute` (body: `{ sql, env, remote }`)
3. **`gctrl wrangler d1 migrations apply`** — `POST /api/wrangler/d1/{db}/migrations/apply`
4. **`gctrl wrangler deploy`** — `POST /api/wrangler/deploy` (body: `{ env, dryRun }`)
5. **`gctrl wrangler tail`** — `GET /api/wrangler/tail?env=…` (SSE — stream logs)

`deploy.yml` migrates as each op lands:

```yaml
# Before
- run: pnpm exec wrangler d1 migrations apply gctrl-board-preview-db --env preview --remote

# After
- run: pnpm exec gctrl wrangler d1 migrations apply gctrl-board-preview-db --env preview --remote
```

`cloudflare/wrangler-action@v3` stays for now — replacing it requires the
kernel driver to expose everything the action does (publish + secrets). Park
until v1.

## `dotenvx` — Secrets

Dotenvx is a developer tool, not a kernel driver — the kernel reads env vars
directly from its process. Dotenvx only handles the encrypt/decrypt boundary.

Workflow:

- `.env` (plaintext) — gitignored, decrypted locally on demand.
- `.env.keys` — private key, **never committed** (dotenvx marks it so).
- `.env.vault` — encrypted envelope, **safe to commit**, read in CI.
- `.env.example` — schema/template, committed.

CI loads secrets with `pnpm exec dotenvx run -- <command>` once `.env.vault`
exists. For now it's not wired — production secrets still flow through GitHub
Actions repo secrets.

## Hook Policy

`.claude/settings.json` pre-tool-use hooks currently gate PR creation on
`npm run build` + `biome lint`. After `gctrl gh prs create` lands, extend the
hook to *also* reject raw `gh pr create` in favour of `gctrl gh prs create`,
completing the dogfood loop.

## Acceptance

Dogfooding is "done" when:

- [ ] `rg "\\bgh (pr|issue|run|workflow|api)\\b" .github/ .claude/` returns no matches outside this spec.
- [ ] `rg "\\bwrangler\\b" .github/ | grep -v "gctrl wrangler"` returns no matches outside this spec.
- [ ] Pre-PR hook rejects raw `gh pr create`.
- [ ] `gctrl gh prs create` used at least once in a published PR.
