//! Launch, quit and the app-wide services. Order: desktop-gpui.md § Launch
//! Sequence — the status item, menus and first window appear before the
//! kernel is ready; views show "Kernel starting…" until their first answer.

use crate::kernel::auth::TokenSource;
use crate::kernel::sidecar::{self, Probe, Sidecar, SidecarConfig};
use crate::kernel::{HttpKernel, Kernel, api::comm};
use crate::platform::{login_item, status_item::StatusItem, updater, url_scheme, vault};
use crate::shell::{Route, menus, windows};
use crate::{kernel, ui};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AsyncApp, Entity, Global, PathPromptOptions, QuitMode};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Services that live as long as the app.
struct Services {
    /// Created after the first frame paints, off the launch path.
    status: Option<Entity<StatusItem>>,
    sidecar: Arc<Mutex<Option<Sidecar>>>,
    staged_update: Arc<Mutex<Option<updater::Staged>>>,
}

impl Global for Services {}

/// The kernel's data directory (`--db <dir>/gctrl.duckdb`); it also holds
/// the API token file.
pub fn data_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join("Library/Application Support/gctrl")
}

/// The app's own state: `vault-config.json`, the Login Item marker and the
/// New agent choice. Every gctrl desktop build has used this directory, so an
/// upgrade keeps the operator's vault and Login Item without asking again.
pub fn user_data_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join("Library/Application Support/gctrl-desktop")
}

/// A bundle under `/Applications` or `~/Applications`: the only place the
/// app registers itself as a Login Item, so a dev bundle never does.
pub fn is_installed(app: &Path) -> bool {
    let home = std::env::var("HOME").unwrap_or_default();
    app.parent().is_some_and(|dir| {
        dir == Path::new("/Applications") || dir == Path::new(&home).join("Applications")
    })
}

fn log_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join("Library/Logs/gctrl")
}

/// The running `.app`, when launched from a bundle.
pub fn bundle() -> Option<PathBuf> {
    updater::bundle_of(&std::env::current_exe().ok()?)
}

/// `--route <path>` from the command line, under the window-route rules (absolute, at most 512 bytes, `[A-Za-z0-9-_/.]`).
pub fn initial_route(args: &[String]) -> Route {
    let path = args
        .iter()
        .position(|a| a == "--route")
        .and_then(|i| args.get(i + 1))
        .map(|s| s.trim().to_string())
        .filter(|r| {
            r.len() <= 512
                && r.starts_with('/')
                && !r.starts_with("//")
                && r.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_/.".contains(&b))
        });
    path.map(|p| Route::parse(&p)).unwrap_or(Route::Agents)
}

fn handle_url(raw: &str, cx: &mut App) {
    match url_scheme::dispatch(raw) {
        Some(url_scheme::Dispatch::Focus(body)) => {
            let k = kernel::client(cx);
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = comm::focus(&*k, &body) {
                        log::warn!("gctrl:// focus failed: {e}");
                    }
                })
                .detach();
        }
        Some(url_scheme::Dispatch::Open(path)) => {
            windows::route_into_recent(Route::parse(path), cx)
        }
        None => log::debug!("dropped gctrl:// URL not in the allowlist"),
    }
}

/// Supervise the bundled kernel unless a kernel on the port proves it holds
/// the API token. The vault is resolved only then, asking once if nothing
/// is set or stored. Runs only when the bundle carries a kernel, or in dev
/// with `GCTRL_KERNEL_DEV_PATH`.
fn start_kernel(cx: &mut App, slot: Arc<Mutex<Option<Sidecar>>>) {
    let exe = std::env::current_exe().unwrap_or_default();
    let bin = sidecar::bundled_kernel(&exe).or_else(|| {
        cfg!(debug_assertions)
            .then(|| {
                std::env::var("GCTRL_KERNEL_DEV_PATH")
                    .ok()
                    .map(PathBuf::from)
            })
            .flatten()
    });
    let Some(bin) = bin else {
        log::info!(
            "no bundled kernel; using the kernel on :{}",
            sidecar::KERNEL_PORT
        );
        return;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        let port = sidecar::KERNEL_PORT;
        let found = cx
            .background_executor()
            .spawn(async move { sidecar::probe(port, &TokenSource::from_env(&data_dir())) })
            .await;
        match found {
            Probe::Kernel => {
                log::info!("kernel on :{port} proved its token; not spawning");
                return;
            }
            // The supervisor keeps probing and spawns once the port is free;
            // requests fail with "not the gctrl kernel" until then.
            Probe::Foreign(why) => log::error!(
                "port {port} is held by a process that is not the gctrl kernel ({why}); not spawning"
            ),
            Probe::Absent => {}
        }
        let user_data = user_data_dir();
        let default_vault = user_data.join("vault");
        let env = std::env::var("GCTRL_BOARD_DIR").ok();
        let dir = match vault::resolve(env.as_deref(), &user_data) {
            vault::Resolved::Dir(d) => d,
            vault::Resolved::Ask => {
                let picker = cx.update(|cx| {
                    cx.prompt_for_paths(PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: Some("Use as gctrl vault".into()),
                    })
                });
                let chosen = picker
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .flatten()
                    .and_then(|mut v| v.pop());
                vault::choose(&user_data, chosen, &default_vault)
            }
        };
        launch(bin, data_dir(), dir, slot);
    })
    .detach();
}

fn launch(bin: PathBuf, data: PathBuf, vault_dir: PathBuf, slot: Arc<Mutex<Option<Sidecar>>>) {
    let cfg = SidecarConfig {
        bin,
        port: sidecar::KERNEL_PORT,
        data_dir: data,
        vault_dir: Some(vault_dir),
    };
    let host = Arc::new(sidecar::OsHost::new(
        TokenSource::from_env(&cfg.data_dir),
        Some(log_dir().join("desktop-kernel.log")),
    ));
    *slot.lock().unwrap() = Some(Sidecar::start(cfg, host));
}

fn update_cache_dir() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok().filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Caches/gctrl"))
}

fn start_updater(cx: &mut App, staged: Arc<Mutex<Option<updater::Staged>>>) {
    let env = std::env::var("GCTRL_UPDATES").ok();
    let (Ok(exe), Some(cache)) = (std::env::current_exe(), update_cache_dir()) else {
        return;
    };
    let current = env!("CARGO_PKG_VERSION").to_string();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // `codesign` runs off the launch path.
        let packaged = cx
            .background_executor()
            .spawn(async move { updater::packaged(&exe) })
            .await;
        if !updater::should_check(packaged.is_some(), env.as_deref()) {
            log::info!("updates off: not a Developer ID signed bundle, or GCTRL_UPDATES=0");
            return;
        }
        let Some(running) = packaged else { return };
        loop {
            let (running2, cache2, current2) = (running.clone(), cache.clone(), current.clone());
            let result = cx
                .background_executor()
                .spawn(async move { updater::check_and_stage(&current2, &running2, &cache2) })
                .await;
            match result {
                Ok(Some(update)) => {
                    log::info!("gctrl {} staged; installs at quit", update.version);
                    *staged.lock().unwrap() = Some(update);
                }
                Ok(None) => {}
                Err(e) => log::info!("update check: {e}"),
            }
            cx.background_executor().timer(updater::CHECK_EVERY).await;
        }
    })
    .detach();
}

fn init_logging() {
    struct Stderr;
    impl log::Log for Stderr {
        fn enabled(&self, m: &log::Metadata) -> bool {
            m.level() <= log::Level::Info || m.target().starts_with("gctrl")
        }
        fn log(&self, r: &log::Record) {
            if self.enabled(r.metadata()) {
                eprintln!("[gctrl {}] {}", r.level(), r.args());
            }
        }
        fn flush(&self) {}
    }
    static LOGGER: Stderr = Stderr;
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
}

pub fn run() {
    init_logging();
    let args: Vec<String> = std::env::args().collect();
    let route = initial_route(&args);

    let app = gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::Explicit);

    // URLs can arrive before launch finishes; queue them until it has.
    let (url_tx, mut url_rx) = mpsc::unbounded::<String>();
    app.on_open_urls(move |urls| {
        for u in urls {
            let _ = url_tx.unbounded_send(u);
        }
    });
    app.on_reopen(windows::show_main);

    app.run(move |cx| {
        ui::preinit(cx);
        gpui_kit::init(cx);
        ui::init(cx);
        menus::init(cx);
        Kernel::install(Arc::new(HttpKernel::from_env(&data_dir())), cx);
        #[cfg(feature = "bench")]
        crate::views::agents::bench::install(&args, cx);

        let sidecar_slot = Arc::new(Mutex::new(None));
        let staged = Arc::new(Mutex::new(None));
        cx.set_global(Services {
            status: None,
            sidecar: sidecar_slot.clone(),
            staged_update: staged.clone(),
        });

        cx.on_window_closed(|cx, id| {
            windows::closed(id, cx);
        })
        .detach();

        // The status item waits for the first frame: the window is what the
        // operator is waiting for.
        let first = windows::open(route, cx);
        fn install_status(cx: &mut App) {
            if cx.global::<Services>().status.is_none() {
                let status = StatusItem::install(windows::show_main, cx);
                cx.global_mut::<Services>().status = Some(status);
            }
        }
        cx.spawn(async move |cx: &mut AsyncApp| {
            let first = first.await;
            cx.update(|cx| match first {
                Some(handle) => {
                    let _ = handle.update(cx, |_, window, _| {
                        window.on_next_frame(move |_, cx| install_status(cx));
                    });
                }
                None => install_status(cx),
            });
        })
        .detach();

        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(u) = url_rx.next().await {
                cx.update(|cx| handle_url(&u, cx));
            }
        })
        .detach();

        start_kernel(cx, sidecar_slot);
        if let Some(app_dir) = bundle() {
            let user_data = user_data_dir();
            let outcome = login_item::ensure_registered(&login_item::MacLoginItem {
                packaged: is_installed(&app_dir),
                data_dir: &user_data,
            });
            log::info!("login item: {outcome:?}");
        }
        start_updater(cx, staged);

        cx.on_app_quit(|cx| {
            let services = cx.global::<Services>();
            // Stop synchronously: on_app_quit futures get only 200 ms.
            if let Some(s) = services.sidecar.lock().unwrap().as_ref() {
                s.stop();
            }
            // The staged bundle is checked again right before the move.
            if let (Some(staged), Some(installed)) =
                (services.staged_update.lock().unwrap().take(), bundle())
                && let Err(e) =
                    updater::install_at_quit(&staged, &installed, env!("CARGO_PKG_VERSION"))
            {
                log::warn!("update not installed: {e}");
            }
            async {}
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn only_an_applications_folder_counts_as_installed() {
        assert!(is_installed(Path::new("/Applications/gctrl.app")));
        let home = std::env::var("HOME").unwrap();
        assert!(is_installed(
            &Path::new(&home).join("Applications/gctrl.app")
        ));
        assert!(!is_installed(Path::new("/tmp/dist/gctrl.app")));
        assert!(!is_installed(Path::new("/Applications/Sub/gctrl.app")));
    }

    #[test]
    fn initial_route_is_agents_unless_a_valid_route_is_given() {
        assert_eq!(initial_route(&args(&["gctrl"])), Route::Agents);
        assert_eq!(
            initial_route(&args(&["gctrl", "--route", "/schedule"])),
            Route::Schedule {
                name: None,
                run_id: None
            }
        );
        assert_eq!(
            initial_route(&args(&["gctrl", "--route", "//evil"])),
            Route::Agents
        );
        assert_eq!(
            initial_route(&args(&["gctrl", "--route", "/a?b=1"])),
            Route::Agents
        );
        assert_eq!(initial_route(&args(&["gctrl", "--route"])), Route::Agents);
    }
}
