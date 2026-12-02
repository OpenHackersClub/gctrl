---
name: reinstall-mac-app
description: Build the native gctrl desktop app (GPUI, `apps/gctrl-desktop/native/`) from the current branch with `bundle.sh --arch native` and replace /Applications/gctrl.app with it. Quits the running app, smoke-tests the new bundle in place, moves the old app into a backup directory, copies the new one with `ditto`, and relaunches. Usage - /reinstall-mac-app [--branch <ref>] [--skip-pull] [--backup-dir <dir>] (defaults to the current HEAD; --branch checks that ref out first; --skip-pull leaves the working tree alone; --backup-dir sets where the old app goes, default ~/.local/share/gctrl/app-backups).
---

Rebuild and replace `/Applications/gctrl.app`. The operator runs this when the installed app should reflect the current code, typically after a desktop or kernel change merges to main.

Six phases: **prep → build → quit → validate → install → relaunch**. Each phase has its own failure mode; surface the error and stop rather than carrying a broken artifact forward.

The **validate** phase launches the new bundle from its build directory and checks it before `/Applications/gctrl.app` is touched. A broken build never replaces a working install.

## Inputs

The argument string is optional. Parse:

- `--branch <ref>` (or `-b <ref>`): check out this ref before building. No-op if HEAD is already on it. If the working tree is dirty, abort with a clear message; never stash.
- `--skip-pull`: no `git fetch`; build whatever HEAD points at.
- `--backup-dir <dir>`: the directory that receives the old app. Default `~/.local/share/gctrl/app-backups`.

Default: build the current HEAD as-is, after a `git fetch origin` so the operator knows whether the checkout is behind.

## Phase 1: Prep

1. Confirm macOS: `uname` is `Darwin`.
2. Unless `--skip-pull`: `git fetch origin` and report `git log --oneline HEAD..origin/main`.
3. If `--branch <ref>` was passed: `git checkout <ref>` (only if the working tree is clean).
4. Confirm the checkout: `apps/gctrl-desktop/native/scripts/bundle.sh` exists. If not, abort.
5. Confirm full Xcode: `xcode-select -p` must not point at `CommandLineTools`. GPUI needs the Xcode SDK.
6. Confirm the Metal toolchain: `xcrun metal --version` succeeds. If it fails, run `xcodebuild -downloadComponent MetalToolchain` and re-check.
7. Install the app's Rust toolchain: `cd apps/gctrl-desktop/native && rustup toolchain install`. It reads `rust-toolchain.toml` (Rust 1.100.1 with both apple-darwin targets). The kernel builds on the default toolchain at the repo root.
8. Confirm `node` is on PATH; `bundle.sh` reads the bundle identifier from `apps/gctrl-desktop/package.json` with it.

Run no tests here. Tests belong in CI.

## Phase 2: Build

From the repo root:

```sh
bash apps/gctrl-desktop/native/scripts/bundle.sh --arch native
```

It builds the app and the kernel for the host architecture only, signs the kernel and then the bundle, and writes `apps/gctrl-desktop/native/dist/gctrl.app` with a DMG, the feed zip and `latest.json` next to it. Save the app path as `NEW_APP`.

Run it in the background (`run_in_background: true`) and tee its output to `.tmp/reinstall-<timestamp>.log`, so the operator can tail it. Do not poll inline; the runtime reports completion.

Signing follows the environment:

- `GCTRL_SIGN_IDENTITY` unset (the usual local case): the bundle is signed ad hoc and not notarized. Fine for a personal install, not for distribution. An ad-hoc app installs no updates from the feed, and macOS privacy grants (Accessibility, Automation) keyed to the old signature need granting again.
- `GCTRL_SIGN_IDENTITY` set to a Developer ID Application identity: Developer ID signature; notarized as well when `APPLE_API_KEY`, `APPLE_API_KEY_ID` and `APPLE_API_ISSUER` are set.

If the build fails, surface the first `cargo`, `codesign` or `hdiutil` error verbatim and stop. Do not attempt code fixes; the operator asked for an install, not a change.

## Phase 3: Quit

A running app cannot be replaced safely.

1. If `pgrep -f "/Applications/gctrl.app/Contents/MacOS/gctrl"` finds the app, quit it: `osascript -e 'tell application "/Applications/gctrl.app" to quit'`. Quit stops the kernel sidecar the app spawned (SIGTERM, then SIGKILL after 5 s).
2. Wait up to 8 s for those processes to exit, then kill stragglers inside the bundle: `pkill -f "/Applications/gctrl.app/Contents/"`. Exit code 1 means nothing was running.
3. Leave any kernel outside the bundle alone: a CLI `gctrld serve` or a launchd-managed `gctrld` keeps serving `:4318`, and the app uses it instead of spawning its own.
4. If `lsof +D /Applications/gctrl.app` still lists open files, surface the holders and ask before forcing.

## Phase 4: Validate (in place, before install)

If any step fails, **stop before Phase 5**. The existing install stays untouched.

1. **Bundle checks**:
   - `codesign --verify --deep --strict "$NEW_APP"` passes.
   - `"$NEW_APP/Contents/MacOS/gctrl"` and `"$NEW_APP/Contents/Resources/kernel/gctrl-kernel"` exist and are executable; `lipo -archs` on each lists the host architecture.
   - `defaults read "$NEW_APP/Contents/Info" CFBundleShortVersionString` returns a version.
2. **Kernel mode**: record whether `lsof -nP -iTCP:4318 -sTCP:LISTEN` shows a listener. With one, the new app uses that external kernel; without one, it spawns its bundled kernel.
3. **Launch in place**: `xattr -dr com.apple.quarantine "$NEW_APP"` (tolerate "no such xattr"), then `open -n "$NEW_APP"`.
4. **App stays up**: after 5 s, `pgrep -f "$NEW_APP/Contents/MacOS/gctrl"` still finds it. A crash on launch ends validation; report the newest `~/Library/Logs/DiagnosticReports/gctrl-*.ips`.
5. **Kernel answers**: poll `curl -fsS http://127.0.0.1:4318/health` every 1 s for up to 30 s; the body has `"status":"ok"`. When no external kernel was listening, `pgrep -f "$NEW_APP/Contents/Resources/kernel/gctrl-kernel"` also finds the bundled sidecar.
6. **First-view endpoints**, each a 2xx with parseable JSON. Every `/api/*` route needs the kernel API token: `$GCTRL_API_TOKEN` when set, else `~/Library/Application Support/gctrl/api-token`. Define `kcurl() { curl -H @<(printf 'Authorization: Bearer %s\n' "${GCTRL_API_TOKEN:-$(cat ~/Library/Application\ Support/gctrl/api-token)}") "$@"; }` in bash; the header goes through a file descriptor, so the token stays out of the process list. A `401` means the token is missing or does not match the running kernel.
   - `kcurl -fsS --max-time 30 http://127.0.0.1:4318/api/agents`: the agents board, the first window's route. It can take up to 30 s on a cold transcript index.
   - `kcurl -fsS --max-time 5 http://127.0.0.1:4318/api/macos/power`: the status item's state. Report `supported` for the summary.
   - `kcurl -fsS --max-time 5 http://127.0.0.1:4318/api/macos/health`: `os` is `macos`. Report `permissions.accessibility` for the summary.
7. **Quit the test instance**: `osascript -e "tell application \"$NEW_APP\" to quit"`, wait up to 8 s, then `pkill -f "$NEW_APP/Contents/"`. Unregister the build copy so `gctrl://` links never resolve to it: `"$LSREGISTER" -u "$NEW_APP"`, where `LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister`.

On failure: surface the failing check verbatim, tell the operator `/Applications/gctrl.app` is unchanged, and stop.

## Phase 5: Install

1. **Move the old app aside**, if one is installed:
   ```sh
   BACKUP="${BACKUP_DIR:-$HOME/.local/share/gctrl/app-backups}/$(date -u +%Y%m%dT%H%M%SZ)"
   mkdir -p "$BACKUP"
   mv /Applications/gctrl.app "$BACKUP/gctrl.app"
   "$LSREGISTER" -u "$BACKUP/gctrl.app"
   ```
   Unregistering keeps LaunchServices from routing `gctrl://` links or Login Item launches to the backup, which carries the same bundle identifier.
2. **Copy the new app**: `ditto "$NEW_APP" /Applications/gctrl.app`. `ditto` preserves the signature, extended attributes and symlinks.
3. If the copy fails, restore the backup with `mv "$BACKUP/gctrl.app" /Applications/gctrl.app` and stop.
4. `xattr -dr com.apple.quarantine /Applications/gctrl.app` (tolerate "no such xattr"), then `"$LSREGISTER" -f /Applications/gctrl.app` so the installed copy owns the `gctrl` scheme.

If `/Applications` needs `sudo`, surface that and ask; never escalate on your own.

## Phase 6: Relaunch and verify

1. `open -a /Applications/gctrl.app`.
2. Repeat Phase 4 steps 4–6 against `/Applications/gctrl.app`. A check that passed in Phase 4 and fails now means the copy is broken: report the difference and the backup path. Do not try to repair it.

## Final summary

```
## Reinstall Summary

**Built from**: <commit SHA> (<branch>)
**Validation**: passed in place before install (bundle signature, launch, /health, /api/agents, /api/macos/power, /api/macos/health)
**Installed at**: /Applications/gctrl.app (<version>)
**Previous app**: <backup path>, or none installed
**Signature**: ad hoc / Developer ID (notarized: yes / no)
**Kernel**: external on :4318 / bundled sidecar
**macOS driver**: power supported=<bool> · permissions.accessibility=<state>

### Next steps
- [ ] If `permissions.accessibility` is not `granted`, open Settings → macOS Spaces in the app and grant Accessibility.
- [ ] After an ad-hoc install, grant Accessibility and Automation again: macOS keys those grants to the code signature.
- [ ] Restore the previous app with: quit gctrl, `mv /Applications/gctrl.app <somewhere>`, `mv <backup path>/gctrl.app /Applications/`.
```

Keep it under 18 lines.

## Guardrails

- Never replace `/Applications/gctrl.app` if Phase 4 failed.
- Never delete the old app; move it into the backup directory. Pruning backups is the operator's call.
- Never escalate to `sudo` on your own.
- Never skip the Quit phase: copying over a running bundle leaves a half-replaced app.
- Never kill a kernel that runs outside the bundle (`gctrld serve`, launchd). Only processes under `gctrl.app/Contents/` belong to the app.
- Never swallow build errors; a misleading "OK" on a failed build is worse than a failure.
- Never open apps that wait for input (for example System Settings); list the action in the summary.
- macOS only. If `uname` is not `Darwin`, abort before Phase 2.
