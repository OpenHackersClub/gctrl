//! Launch, quit and the app-wide services. Order: desktop-gpui.md § Launch
//! Sequence — the status item, menus and first window appear before the
//! kernel is ready; views show "Kernel starting…" until their first answer.

use crate::kernel::sidecar::{self, OsHost, Sidecar, SidecarConfig};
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
    _status: Entity<StatusItem>,
    sidecar: Arc<Mutex<Option<Sidecar>>>,
    staged_update: Arc<Mutex<Option<PathBuf>>>,
}

impl Global for Services {}

pub fn data_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join("Library/Application Support/gctrl")
}

fn log_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    Path::new(&home).join("Library/Logs/gctrl")
}

/// The running `.app`, when launched from a bundle.
pub fn bundle() -> Option<PathBuf> {
    updater::bundle_of(&std::env::current_exe().ok()?)
}

/// `--route <path>` from the command line, under the Electron build's
/// window-route rules (absolute, at most 512 bytes, `[A-Za-z0-9-_/.]`).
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

/// Resolve the vault (asking once if needed), then supervise the bundled
/// kernel. Runs only when the bundle carries a kernel, or in dev with
/// `GCTRL_KERNEL_DEV_PATH`.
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
    let data = data_dir();
    let default_vault = data.join("vault");
    let env = std::env::var("GCTRL_BOARD_DIR").ok();
    let picker = match vault::resolve(env.as_deref(), &data) {
        vault::Resolved::Dir(d) => {
            launch(bin, data, d, slot);
            return;
        }
        vault::Resolved::Ask => cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Use as gctrl vault".into()),
        }),
    };
    cx.spawn(async move |_cx: &mut AsyncApp| {
        let chosen = picker
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .and_then(|mut v| v.pop());
        let dir = vault::choose(&data, chosen, &default_vault);
        launch(bin, data, dir, slot);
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
    let host = Arc::new(OsHost::new(Some(log_dir().join("desktop-kernel.log"))));
    *slot.lock().unwrap() = Some(Sidecar::start(cfg, host));
}

fn start_updater(cx: &mut App, staged: Arc<Mutex<Option<PathBuf>>>) {
    let Some(app) = bundle() else { return };
    if !updater::should_check(true, std::env::var("GCTRL_UPDATES").ok().as_deref()) {
        return;
    }
    let current = env!("CARGO_PKG_VERSION").to_string();
    let cache = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join("Library/Caches/gctrl"))
        .unwrap_or_else(|_| std::env::temp_dir());
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            let (app2, cache2, current2) = (app.clone(), cache.clone(), current.clone());
            let result = cx
                .background_executor()
                .spawn(async move { updater::check_and_stage(&current2, &app2, &cache2) })
                .await;
            match result {
                Ok(Some((bundle, version))) => {
                    log::info!("gctrl {version} staged; installs at quit");
                    *staged.lock().unwrap() = Some(bundle);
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
        gpui_kit::init(cx);
        ui::init(cx);
        menus::init(cx);
        Kernel::install(Arc::new(HttpKernel::from_env()), cx);

        let status = StatusItem::install(windows::show_main, cx);
        let sidecar_slot = Arc::new(Mutex::new(None));
        let staged = Arc::new(Mutex::new(None));
        cx.set_global(Services {
            _status: status,
            sidecar: sidecar_slot.clone(),
            staged_update: staged.clone(),
        });

        cx.on_window_closed(|cx, id| {
            windows::closed(id, cx);
        })
        .detach();

        windows::open(route, cx);

        cx.spawn(async move |cx: &mut AsyncApp| {
            while let Some(u) = url_rx.next().await {
                cx.update(|cx| handle_url(&u, cx));
            }
        })
        .detach();

        start_kernel(cx, sidecar_slot);
        if let Some(app_dir) = bundle() {
            let data = data_dir();
            let outcome = login_item::ensure_registered(&login_item::MacLoginItem {
                packaged: app_dir.extension().is_some(),
                data_dir: &data,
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
            if let (Some(staged), Some(installed)) =
                (services.staged_update.lock().unwrap().take(), bundle())
                && let Err(e) = updater::install_after_exit(&staged, &installed, false)
            {
                log::warn!("update install failed: {e}");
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
