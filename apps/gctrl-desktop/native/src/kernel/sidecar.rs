//! Kernel sidecar supervisor. Rules: gctrl-desktop-gpui.md invariant 4 and
//! desktop-gpui.md § Launch Sequence.
//!
//! - A kernel that answers `GET /health` within 1 s is used as is; the
//!   bundled kernel is not spawned.
//! - Otherwise the bundled `Contents/Resources/kernel/gctrl-kernel` runs,
//!   and an unexpected exit respawns it after 1, 2, 5, 15, then 60 s. A run
//!   that lasted 60 s resets the schedule. Before each respawn the
//!   supervisor probes again, so a kernel started meanwhile wins.
//! - Stop sends SIGTERM, then SIGKILL after 5 s.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
];
pub const STABLE_RUN: Duration = Duration::from_secs(60);
pub const STOP_GRACE: Duration = Duration::from_secs(5);
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
pub const KERNEL_PORT: u16 = 4318;

/// The delay before respawn number `attempt` (0-based).
pub fn backoff(attempt: usize) -> Duration {
    BACKOFF[attempt.min(BACKOFF.len() - 1)]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarState {
    Probing,
    /// Another kernel answers `/health`; nothing was spawned.
    External,
    Running,
    RestartQueued,
    Stopping,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarConfig {
    pub bin: PathBuf,
    pub port: u16,
    pub data_dir: PathBuf,
    pub vault_dir: Option<PathBuf>,
}

/// `gctrl-kernel serve` arguments: loopback only, the DuckDB file in the
/// data dir, and the vault when one is set.
pub fn kernel_args(cfg: &SidecarConfig) -> Vec<String> {
    let mut args = vec![
        "serve".to_string(),
        "--port".into(),
        cfg.port.to_string(),
        "--db".into(),
        cfg.data_dir.join("gctrl.duckdb").display().to_string(),
        "--host".into(),
        "127.0.0.1".into(),
    ];
    if let Some(v) = &cfg.vault_dir {
        args.push("--board-dir".into());
        args.push(v.display().to_string());
    }
    args
}

/// A LaunchServices `PATH` lacks Homebrew and user bin dirs; the kernel's
/// drivers shell out to `gh`, `git` and `wrangler`, so append them.
pub fn augment_path(path: &str, home: &str) -> String {
    let mut dirs: Vec<String> = path
        .split(':')
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect();
    for d in [
        "/opt/homebrew/bin".to_string(),
        "/opt/homebrew/sbin".to_string(),
        "/usr/local/bin".to_string(),
        format!("{home}/.local/bin"),
        format!("{home}/.cargo/bin"),
        format!("{home}/.bun/bin"),
    ] {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs.join(":")
}

/// The bundled kernel next to the running app binary, when the app runs
/// from a `.app` bundle.
pub fn bundled_kernel(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()? != "MacOS" {
        return None;
    }
    let bin = macos.parent()?.join("Resources/kernel/gctrl-kernel");
    bin.is_file().then_some(bin)
}

/// Wakes the supervisor's sleeps when stop is requested.
#[derive(Default)]
pub struct StopSignal {
    stopped: Mutex<bool>,
    cv: Condvar,
}

impl StopSignal {
    pub fn is_set(&self) -> bool {
        *self.stopped.lock().unwrap()
    }

    fn set(&self) {
        *self.stopped.lock().unwrap() = true;
        self.cv.notify_all();
    }

    /// Sleep for `d`; returns false if stop was requested first.
    pub fn sleep(&self, d: Duration) -> bool {
        let guard = self.stopped.lock().unwrap();
        let (guard, _) = self.cv.wait_timeout_while(guard, d, |s| !*s).unwrap();
        !*guard
    }
}

pub trait Proc: Send {
    fn pid(&self) -> u32;
    /// Block until the process exits.
    fn wait(&mut self);
}

/// What the supervisor needs from the OS; tests substitute it.
pub trait Host: Send + Sync + 'static {
    fn healthy(&self, port: u16) -> bool;
    fn spawn(&self, cfg: &SidecarConfig) -> std::io::Result<Box<dyn Proc>>;
    fn sleep(&self, d: Duration, stop: &StopSignal) -> bool {
        stop.sleep(d)
    }
    fn signal(&self, pid: u32, sig: i32) {
        // SAFETY: kill(2) with a pid this supervisor spawned.
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }
}

struct Inner {
    state: Mutex<SidecarState>,
    changed: Condvar,
    pid: Mutex<Option<u32>>,
    stop: StopSignal,
}

impl Inner {
    fn set(&self, s: SidecarState) {
        *self.state.lock().unwrap() = s;
        self.changed.notify_all();
    }
}

#[derive(Clone)]
pub struct Sidecar {
    inner: Arc<Inner>,
    host: Arc<dyn Host>,
}

impl Sidecar {
    /// Probe and, if needed, spawn on a supervisor thread.
    pub fn start(cfg: SidecarConfig, host: Arc<dyn Host>) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(SidecarState::Probing),
            changed: Condvar::new(),
            pid: Mutex::new(None),
            stop: StopSignal::default(),
        });
        let this = Sidecar { inner, host };
        let worker = this.clone();
        std::thread::Builder::new()
            .name("gctrl-sidecar".into())
            .spawn(move || worker.supervise(cfg))
            .expect("spawn sidecar supervisor");
        this
    }

    pub fn state(&self) -> SidecarState {
        *self.inner.state.lock().unwrap()
    }

    /// Wait until the state satisfies `f` or `timeout` passes.
    pub fn wait_for(&self, timeout: Duration, f: impl Fn(SidecarState) -> bool) -> SidecarState {
        let guard = self.inner.state.lock().unwrap();
        let (guard, _) = self
            .inner
            .changed
            .wait_timeout_while(guard, timeout, |s| !f(*s))
            .unwrap();
        *guard
    }

    fn supervise(&self, cfg: SidecarConfig) {
        let mut attempt = 0usize;
        loop {
            if self.inner.stop.is_set() {
                self.inner.set(SidecarState::Stopped);
                return;
            }
            self.inner.set(SidecarState::Probing);
            if self.host.healthy(cfg.port) {
                log::info!("kernel on :{} answers /health; not spawning", cfg.port);
                self.inner.set(SidecarState::External);
                return;
            }
            match self.host.spawn(&cfg) {
                Ok(mut proc) => {
                    *self.inner.pid.lock().unwrap() = Some(proc.pid());
                    self.inner.set(SidecarState::Running);
                    let started = Instant::now();
                    proc.wait();
                    *self.inner.pid.lock().unwrap() = None;
                    if self.inner.stop.is_set() {
                        self.inner.set(SidecarState::Stopped);
                        return;
                    }
                    if started.elapsed() >= STABLE_RUN {
                        attempt = 0;
                    }
                    log::warn!("kernel sidecar exited unexpectedly");
                }
                Err(e) => log::error!("kernel sidecar spawn failed: {e}"),
            }
            self.inner.set(SidecarState::RestartQueued);
            let delay = backoff(attempt);
            attempt += 1;
            if !self.host.sleep(delay, &self.inner.stop) {
                self.inner.set(SidecarState::Stopped);
                return;
            }
        }
    }

    /// Stop the spawned kernel: SIGTERM, then SIGKILL after 5 s. A kernel
    /// the app did not spawn is left running.
    pub fn stop(&self) {
        let state = self.state();
        self.inner.stop.set();
        let pid = *self.inner.pid.lock().unwrap();
        let Some(pid) = pid else {
            if state != SidecarState::Probing {
                self.inner.set(SidecarState::Stopped);
            }
            return;
        };
        self.inner.set(SidecarState::Stopping);
        self.host.signal(pid, libc::SIGTERM);
        let end = self.wait_for(STOP_GRACE, |s| s == SidecarState::Stopped);
        if end != SidecarState::Stopped {
            log::warn!("kernel sidecar ignored SIGTERM for 5 s; sending SIGKILL");
            self.host.signal(pid, libc::SIGKILL);
        }
    }
}

/// The real OS: `/health` over HTTP, `std::process` children.
pub struct OsHost {
    agent: ureq::Agent,
    log_file: Option<PathBuf>,
}

impl OsHost {
    pub fn new(log_file: Option<PathBuf>) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(PROBE_TIMEOUT))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent, log_file }
    }
}

struct OsProc(std::process::Child);

impl Proc for OsProc {
    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn wait(&mut self) {
        let _ = self.0.wait();
    }
}

/// `GET /health` answered `{"status":"ok"}` within the probe timeout.
pub fn probe(agent: &ureq::Agent, port: u16) -> bool {
    let Ok(mut resp) = agent.get(&format!("http://127.0.0.1:{port}/health")).call() else {
        return false;
    };
    if resp.status().as_u16() != 200 {
        return false;
    }
    resp.body_mut()
        .read_json::<serde_json::Value>()
        .ok()
        .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(|s| s == "ok"))
        .unwrap_or(false)
}

impl Host for OsHost {
    fn healthy(&self, port: u16) -> bool {
        probe(&self.agent, port)
    }

    fn spawn(&self, cfg: &SidecarConfig) -> std::io::Result<Box<dyn Proc>> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        if let Some(v) = &cfg.vault_dir {
            std::fs::create_dir_all(v)?;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        let path = augment_path(&std::env::var("PATH").unwrap_or_default(), &home);
        let mut cmd = std::process::Command::new(&cfg.bin);
        cmd.args(kernel_args(cfg))
            .env("PATH", path)
            .stdin(std::process::Stdio::null());
        match self.log_file.as_ref().and_then(|p| {
            std::fs::create_dir_all(p.parent()?).ok()?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .ok()
        }) {
            Some(f) => {
                let err = f.try_clone()?;
                cmd.stdout(f).stderr(err);
            }
            None => {
                cmd.stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
            }
        }
        log::info!("spawning kernel sidecar {}", cfg.bin.display());
        Ok(Box::new(OsProc(cmd.spawn()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn backoff_is_1_2_5_15_then_60_seconds() {
        let secs: Vec<u64> = (0..7).map(|i| backoff(i).as_secs()).collect();
        assert_eq!(secs, [1, 2, 5, 15, 60, 60, 60]);
    }

    #[test]
    fn kernel_args_serve_on_loopback_with_the_vault() {
        let cfg = SidecarConfig {
            bin: "/b/gctrl-kernel".into(),
            port: 4318,
            data_dir: "/d".into(),
            vault_dir: Some("/v".into()),
        };
        assert_eq!(
            kernel_args(&cfg),
            [
                "serve",
                "--port",
                "4318",
                "--db",
                "/d/gctrl.duckdb",
                "--host",
                "127.0.0.1",
                "--board-dir",
                "/v"
            ]
        );
    }

    #[test]
    fn augment_path_appends_missing_dirs_once() {
        let p = augment_path("/usr/bin:/opt/homebrew/bin", "/h");
        assert_eq!(
            p,
            "/usr/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/h/.local/bin:/h/.cargo/bin:/h/.bun/bin"
        );
    }

    #[test]
    fn bundled_kernel_only_inside_an_app_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("gctrl.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Resources/kernel")).unwrap();
        std::fs::write(app.join("Resources/kernel/gctrl-kernel"), "").unwrap();
        assert_eq!(
            bundled_kernel(&app.join("MacOS/gctrl")),
            Some(app.join("Resources/kernel/gctrl-kernel"))
        );
        assert_eq!(bundled_kernel(&tmp.path().join("target/debug/gctrl")), None);
    }

    struct Exits;
    impl Proc for Exits {
        fn pid(&self) -> u32 {
            42
        }
        fn wait(&mut self) {}
    }

    struct FakeHost {
        healthy_after: usize,
        probes: AtomicUsize,
        spawns: AtomicUsize,
        sleeps: Mutex<Vec<u64>>,
        max_sleeps: usize,
    }

    impl Host for FakeHost {
        fn healthy(&self, _port: u16) -> bool {
            self.probes.fetch_add(1, Ordering::SeqCst) >= self.healthy_after
        }
        fn spawn(&self, _cfg: &SidecarConfig) -> std::io::Result<Box<dyn Proc>> {
            self.spawns.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Exits))
        }
        fn sleep(&self, d: Duration, _stop: &StopSignal) -> bool {
            let mut s = self.sleeps.lock().unwrap();
            s.push(d.as_secs());
            s.len() < self.max_sleeps
        }
        fn signal(&self, _pid: u32, _sig: i32) {}
    }

    fn cfg() -> SidecarConfig {
        SidecarConfig {
            bin: "/x".into(),
            port: 1,
            data_dir: std::env::temp_dir(),
            vault_dir: None,
        }
    }

    fn host(healthy_after: usize, max_sleeps: usize) -> Arc<FakeHost> {
        Arc::new(FakeHost {
            healthy_after,
            probes: AtomicUsize::new(0),
            spawns: AtomicUsize::new(0),
            sleeps: Mutex::new(Vec::new()),
            max_sleeps,
        })
    }

    #[test]
    fn a_healthy_kernel_is_used_and_nothing_spawns() {
        let h = host(0, 10);
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::External);
        assert_eq!(end, SidecarState::External);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_exiting_kernel_respawns_on_the_backoff_schedule() {
        let h = host(usize::MAX, 6);
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Stopped);
        assert_eq!(end, SidecarState::Stopped);
        assert_eq!(*h.sleeps.lock().unwrap(), [1, 2, 5, 15, 60, 60]);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn a_kernel_started_meanwhile_wins_over_a_respawn() {
        // Not healthy at launch, healthy at the second probe.
        let h = host(1, 10);
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::External);
        assert_eq!(end, SidecarState::External);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 1);
    }
}
