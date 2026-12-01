# gctrl-desktop

The gctrl desktop app: a native macOS app in Rust on [GPUI](https://www.gpui.rs/). It renders the agents board, issue board, Gantt, analytics, schedule and settings views natively, owns the menu-bar status item and the `gctrl://` URL scheme, and supervises the bundled kernel sidecar. It reaches kernel state only through the kernel HTTP API on `127.0.0.1:4318`.

Specs:

- Architecture: [`vault/specs/architecture/apps/gctrl-desktop-gpui.md`](../../vault/specs/architecture/apps/gctrl-desktop-gpui.md)
- Implementation: [`vault/specs/implementation/apps/desktop-gpui.md`](../../vault/specs/implementation/apps/desktop-gpui.md)
- Decision record: [`vault/specs/architecture/apps/adr-desktop-gpui.md`](../../vault/specs/architecture/apps/adr-desktop-gpui.md)

## Layout

| Path | Holds |
| --- | --- |
| `native/` | The app crate (`gctrl-desktop`, binary `gctrl`), its own Cargo workspace: `src/`, `tests/`, `Info.plist`, `entitlements.plist`, `assets/`, `rust-toolchain.toml` |
| `native/scripts/bundle.sh` | Builds, signs, notarizes and packages `gctrl.app` |
| `package.json` | `build.appId` and `build.productName`, which `bundle.sh` reads; pnpm scripts that call the crate |
| `build/icon.png`, `build/icon.icns` | App icon; `scripts/build-icon.sh` regenerates the `.icns` |
| `bench/ui-runtime/` | UI-runtime benchmark harness and its results |

## Requirements

- macOS 13 or later.
- Full Xcode, selected with `xcode-select`; the Command Line Tools alone lack the SDK GPUI needs.
- The Metal toolchain. If `xcrun metal --version` fails, run `xcodebuild -downloadComponent MetalToolchain`.
- Rust 1.100.1, pinned in `native/rust-toolchain.toml` with both `apple-darwin` targets, `clippy` and `rustfmt`. `gpui-pre` 0.3.15 needs Rust 1.98 or later. Run `rustup toolchain install` in `native/` to install the pin. The kernel builds on the default toolchain at the repo root.
- `node` on `PATH`, for `bundle.sh` to read `build.appId`.

## Develop

Start a kernel, then run a dev build of the app against it:

```sh
gctrl serve                      # or ./dev.sh, which also starts the board SPA
cd apps/gctrl-desktop/native
cargo run                        # opens at /agents
cargo run -- --route /schedule   # opens at another route
```

A dev build carries no bundled kernel, so it uses the kernel on `:4318`. Dev-build settings:

| Variable | Effect |
| --- | --- |
| `GCTRL_KERNEL_URL` | Kernel base URL (default `http://127.0.0.1:4318`) |
| `GCTRL_KERNEL_DEV_PATH` | A `gctrld` binary for the app to supervise as its sidecar |
| `GCTRL_BOARD_DIR` | Vault directory for a kernel the app supervises; skips the stored choice and the folder picker |

Dev builds never check for updates; `GCTRL_UPDATES=0` turns the check off in a packaged build.

## Test and lint

```sh
pnpm --filter gctrl-desktop test     # cd native && cargo test
pnpm --filter gctrl-desktop lint     # cd native && cargo clippy --all-targets -- -D warnings
```

`cargo test` runs the pure-logic tests, the `#[gpui::test]` view tests against `FakeKernel`, and the contract tests in `native/tests/`.

## Bundle

```sh
pnpm --filter gctrl-desktop build                           # bash native/scripts/bundle.sh (universal2)
bash apps/gctrl-desktop/native/scripts/bundle.sh --arch native   # host architecture only, faster
```

`bundle.sh` writes `native/dist/gctrl.app`, `gctrl-<version>.dmg`, the update-feed zip `gctrl-<version>-mac.zip` and `latest.json`. The version comes from `native/Cargo.toml`.

| Option or variable | Effect |
| --- | --- |
| `--arch native` | Build the app and kernel for the host architecture only |
| `--skip-kernel` | Bundle no kernel; the app then needs a running kernel |
| `GCTRL_KERNEL_BIN` | Bundle this prebuilt universal kernel instead of building one |
| `CARGO_TARGET_DIR` | Cargo target directory for the app; the kernel builds in `$CARGO_TARGET_DIR-kernel` |
| `GCTRL_SIGN_IDENTITY` | Developer ID Application identity; unset means an ad-hoc signature |
| `APPLE_API_KEY`, `APPLE_API_KEY_ID`, `APPLE_API_ISSUER` | App Store Connect key; with a Developer ID identity, the bundle is notarized and stapled |

An ad-hoc-signed bundle runs on the machine that built it but is not distributable and installs no updates. Signing setup and the CI secrets are in [desktop-gpui.md § Code Signing and Notarization](../../vault/specs/implementation/apps/desktop-gpui.md#code-signing-and-notarization).

## Install

The `/reinstall-mac-app` skill (`.claude/skills/reinstall-mac-app/SKILL.md`) builds with `--arch native`, smoke-tests the bundle, moves the installed app into a backup directory, copies the new one and relaunches it. By hand:

```sh
osascript -e 'tell application "/Applications/gctrl.app" to quit'
mkdir -p ~/.local/share/gctrl/app-backups
mv /Applications/gctrl.app ~/.local/share/gctrl/app-backups/gctrl-$(date -u +%Y%m%dT%H%M%SZ).app
ditto apps/gctrl-desktop/native/dist/gctrl.app /Applications/gctrl.app
open -a /Applications/gctrl.app
```

## Release

`.github/workflows/release-mac.yml` runs on `v*` tags and on manual dispatch. A `build` job with no secrets runs `bundle.sh --stage build` and uploads the ad-hoc-signed app. On a `v*` tag, a `publish` job in the `release` environment runs `bundle.sh --stage package` on that app with the Developer ID certificate and App Store Connect key from the environment's secrets, attaches the DMG, zip and `latest.json` to the GitHub Release, and publishes the zip and `latest.json` to the update feed in R2. A dispatch from a branch builds only. Without the signing secrets, `publish` attaches the ad-hoc-signed build and skips the feed. Details: [desktop-gpui.md § CI secrets](../../vault/specs/implementation/apps/desktop-gpui.md#ci-secrets).
