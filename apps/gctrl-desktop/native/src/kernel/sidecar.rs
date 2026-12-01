//! Kernel sidecar supervisor. Rules: gctrl-desktop-gpui.md invariant 4 and
//! desktop-gpui.md § Launch Sequence.
//!
//! - A process that answers on the port within 1 s must prove it holds the
//!   API token ([`super::auth`]). A kernel that proves it is used as is; a
//!   process that cannot is reported and nothing is spawned while it holds
//!   the port.
//! - When nothing answers, the bundled
//!   `Contents/Resources/kernel/gctrl-kernel` runs, and an unexpected exit
//!   respawns it after 1, 2, 5, 15, then 60 s. A run that lasted 60 s
//!   resets the schedule. Before each respawn the supervisor probes again,
//!   so a kernel started meanwhile wins.
//! - Stop sends SIGTERM, then SIGKILL after 5 s.

use super::auth::{self, Proof, TokenSource};
use super::client::{HttpKernel, KernelClient as _, KernelError, Request};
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
    /// Another kernel answers and proved it holds the token; nothing was
    /// spawned.
    External,
    /// A process that did not prove it holds the token holds the port;
    /// nothing was spawned. The supervisor probes again on the backoff
    /// schedule.
    Foreign,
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

/// What answers on the kernel port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probe {
    /// Nothing answers: the port is free.
    Absent,
    /// A kernel that proved it holds the API token.
    Kernel,
    /// Something answers but did not prove it holds the token.
    Foreign(String),
}

pub trait Proc: Send {
    fn pid(&self) -> u32;
    /// Block until the process exits.
    fn wait(&mut self);
}

/// What the supervisor needs from the OS; tests substitute it.
pub trait Host: Send + Sync + 'static {
    fn probe(&self, port: u16) -> Probe;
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
            match self.host.probe(cfg.port) {
                Probe::Kernel => {
                    log::info!("kernel on :{} proved its token; not spawning", cfg.port);
                    self.inner.set(SidecarState::External);
                    return;
                }
                Probe::Foreign(why) => {
                    log::error!(
                        "port {} is held by a process that is not the gctrl kernel ({why}); not spawning",
                        cfg.port
                    );
                    self.inner.set(SidecarState::Foreign);
                }
                Probe::Absent => {
                    self.run_once(&cfg, &mut attempt);
                    if self.inner.stop.is_set() {
                        self.inner.set(SidecarState::Stopped);
                        return;
                    }
                    self.inner.set(SidecarState::RestartQueued);
                }
            }
            let delay = backoff(attempt);
            attempt += 1;
            if !self.host.sleep(delay, &self.inner.stop) {
                self.inner.set(SidecarState::Stopped);
                return;
            }
        }
    }

    /// Spawn the kernel and wait for it to exit. A run that lasted
    /// [`STABLE_RUN`] resets the backoff schedule.
    fn run_once(&self, cfg: &SidecarConfig, attempt: &mut usize) {
        match self.host.spawn(cfg) {
            Ok(mut proc) => {
                *self.inner.pid.lock().unwrap() = Some(proc.pid());
                self.inner.set(SidecarState::Running);
                let started = Instant::now();
                proc.wait();
                *self.inner.pid.lock().unwrap() = None;
                if self.inner.stop.is_set() {
                    return;
                }
                if started.elapsed() >= STABLE_RUN {
                    *attempt = 0;
                }
                log::warn!("kernel sidecar exited unexpectedly");
            }
            Err(e) => log::error!("kernel sidecar spawn failed: {e}"),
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

/// The real OS: the probe over HTTP, `std::process` children.
pub struct OsHost {
    tokens: TokenSource,
    log_file: Option<PathBuf>,
}

impl OsHost {
    pub fn new(tokens: TokenSource, log_file: Option<PathBuf>) -> Self {
        Self { tokens, log_file }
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

/// What answers on `127.0.0.1:port`: nothing, a kernel that proves it
/// holds the token, or anything else. Any HTTP answer to `GET /health`
/// means the port is taken; only a valid proof makes it the kernel. No
/// request carries the token.
pub fn probe(port: u16, tokens: &TokenSource) -> Probe {
    let k = HttpKernel::new(format!("http://127.0.0.1:{port}"), tokens.clone());
    let health = Request::get("/health").anonymous().timeout(PROBE_TIMEOUT);
    if let Err(KernelError::Unreachable(_)) = k.send(health) {
        return Probe::Absent;
    }
    match auth::prove(&k, tokens, PROBE_TIMEOUT) {
        Proof::Verified(_) => Probe::Kernel,
        Proof::Unreachable(_) => Probe::Absent,
        Proof::Refused(why) => Probe::Foreign(why),
    }
}

impl Host for OsHost {
    fn probe(&self, port: u16) -> Probe {
        probe(port, &self.tokens)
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
    use crate::testing::StubServer;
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
        /// What probe number `n` (0-based) finds.
        answers: Box<dyn Fn(usize) -> Probe + Send + Sync>,
        probes: AtomicUsize,
        spawns: AtomicUsize,
        sleeps: Mutex<Vec<u64>>,
        max_sleeps: usize,
    }

    impl Host for FakeHost {
        fn probe(&self, _port: u16) -> Probe {
            (self.answers)(self.probes.fetch_add(1, Ordering::SeqCst))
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

    fn host(
        max_sleeps: usize,
        answers: impl Fn(usize) -> Probe + Send + Sync + 'static,
    ) -> Arc<FakeHost> {
        Arc::new(FakeHost {
            answers: Box::new(answers),
            probes: AtomicUsize::new(0),
            spawns: AtomicUsize::new(0),
            sleeps: Mutex::new(Vec::new()),
            max_sleeps,
        })
    }

    fn foreign() -> Probe {
        Probe::Foreign("/api/auth/proof answered HTTP 404".into())
    }

    #[test]
    fn a_proven_kernel_is_used_and_nothing_spawns() {
        let h = host(10, |_| Probe::Kernel);
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::External);
        assert_eq!(end, SidecarState::External);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_exiting_kernel_respawns_on_the_backoff_schedule() {
        let h = host(6, |_| Probe::Absent);
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Stopped);
        assert_eq!(end, SidecarState::Stopped);
        assert_eq!(*h.sleeps.lock().unwrap(), [1, 2, 5, 15, 60, 60]);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 6);
    }

    #[test]
    fn a_kernel_started_meanwhile_wins_over_a_respawn() {
        // Free at launch, a proven kernel at the second probe.
        let h = host(10, |n| if n == 0 { Probe::Absent } else { Probe::Kernel });
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::External);
        assert_eq!(end, SidecarState::External);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_process_that_cannot_prove_itself_holds_the_port_and_nothing_spawns() {
        let h = host(3, |_| foreign());
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Stopped);
        assert_eq!(end, SidecarState::Stopped);
        assert_eq!(h.probes.load(Ordering::SeqCst), 3);
        assert_eq!(*h.sleeps.lock().unwrap(), [1, 2, 5]);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_foreign_state_holds_while_the_supervisor_waits() {
        let h = Arc::new(FakeHost {
            answers: Box::new(|_| foreign()),
            probes: AtomicUsize::new(0),
            spawns: AtomicUsize::new(0),
            sleeps: Mutex::new(Vec::new()),
            max_sleeps: usize::MAX,
        });
        // A real sleep: the state stays `Foreign` until stop.
        struct Waits(Arc<FakeHost>);
        impl Host for Waits {
            fn probe(&self, port: u16) -> Probe {
                self.0.probe(port)
            }
            fn spawn(&self, cfg: &SidecarConfig) -> std::io::Result<Box<dyn Proc>> {
                self.0.spawn(cfg)
            }
            fn signal(&self, _pid: u32, _sig: i32) {}
        }
        let s = Sidecar::start(cfg(), Arc::new(Waits(h.clone())));
        let state = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Foreign);
        assert_eq!(state, SidecarState::Foreign);
        s.stop();
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Stopped);
        assert_eq!(end, SidecarState::Stopped);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_kernel_spawns_once_a_foreign_process_frees_the_port() {
        let h = host(2, |n| if n == 0 { foreign() } else { Probe::Absent });
        let s = Sidecar::start(cfg(), h.clone());
        let end = s.wait_for(Duration::from_secs(2), |s| s == SidecarState::Stopped);
        assert_eq!(end, SidecarState::Stopped);
        assert_eq!(h.spawns.load(Ordering::SeqCst), 1);
    }

    // ── The OS probe over HTTP ──

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn tokens() -> TokenSource {
        TokenSource::new(Some(TOKEN.into()), "/nonexistent/api-token".into())
    }

    /// A stub on the port: `/health` answers ok; the proof route answers
    /// with the proof for `proves`, or 404 when `None`.
    fn stub(proves: Option<&'static str>) -> StubServer {
        StubServer::start(move |req| match (req.path.as_str(), proves) {
            ("/health", _) => (200, r#"{"status":"ok"}"#.into()),
            (p, Some(token)) if p.starts_with("/api/auth/proof?nonce=") => {
                let nonce = &p["/api/auth/proof?nonce=".len()..];
                (
                    200,
                    format!(r#"{{"proof":"{}"}}"#, auth::proof(token, nonce)),
                )
            }
            _ => (404, r#"{"error":"not found"}"#.into()),
        })
    }

    #[test]
    fn os_probe_proof_ok_is_the_kernel() {
        let server = stub(Some(TOKEN));
        assert_eq!(probe(server.port, &tokens()), Probe::Kernel);
        assert!(server.seen().iter().all(|r| r.authorization.is_none()));
    }

    #[test]
    fn os_probe_proof_wrong_is_foreign() {
        let server = stub(Some("another-token"));
        assert_eq!(
            probe(server.port, &tokens()),
            Probe::Foreign("its proof does not match the API token".into())
        );
        assert!(server.seen().iter().all(|r| r.authorization.is_none()));
    }

    #[test]
    fn os_probe_proof_missing_is_foreign() {
        let server = stub(None);
        assert_eq!(
            probe(server.port, &tokens()),
            Probe::Foreign("/api/auth/proof answered HTTP 404".into())
        );
        assert!(server.seen().iter().all(|r| r.authorization.is_none()));
    }

    #[test]
    fn os_probe_of_a_free_port_is_absent() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(probe(port, &tokens()), Probe::Absent);
    }
}
