use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GctlConfig {
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub otel: OtelConfig,
    #[serde(default)]
    pub proxy: ProxyConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub guardrails: GuardrailsConfig,
    #[serde(default)]
    pub net: NetConfig,
    #[serde(default)]
    pub scheduler: SchedulerConfig,
}

impl Default for GctlConfig {
    fn default() -> Self {
        Self {
            storage: StorageConfig::default(),
            otel: OtelConfig::default(),
            proxy: ProxyConfig::default(),
            sync: SyncConfig::default(),
            guardrails: GuardrailsConfig::default(),
            net: NetConfig::default(),
            scheduler: SchedulerConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    pub db_path: PathBuf,
    pub retention_days: u32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            db_path: gctrl_data_dir().join("gctrl.duckdb"),
            retention_days: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OtelConfig {
    pub listen_port: u16,
    pub listen_host: String,
}

impl Default for OtelConfig {
    fn default() -> Self {
        Self {
            listen_port: 4318,
            listen_host: "127.0.0.1".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    pub listen_port: u16,
    pub listen_host: String,
    pub allowed_domains: Vec<String>,
    pub rate_limit_rps: Option<u32>,
    /// Redact these query-string param names before persisting URLs.
    pub redact_query_params: Vec<String>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            listen_port: 8080,
            listen_host: "127.0.0.1".into(),
            allowed_domains: vec![],
            rate_limit_rps: None,
            redact_query_params: vec![
                "access_token".into(),
                "api_key".into(),
                "code".into(),
                "token".into(),
            ],
        }
    }
}

impl ProxyConfig {
    /// Directory where the MITM CA cert + key live. Resolves under
    /// `gctrl_data_dir()`, so the proxy CA tracks the same OS-native
    /// location as the DuckDB store.
    pub fn ca_dir() -> PathBuf {
        gctrl_data_dir().join("proxy/ca")
    }
}

/// Public helper — the gctrl data directory.
///
/// Per-OS native location (Apple's File System Programming Guide / XDG):
/// - macOS: `~/Library/Application Support/gctrl/`
/// - Linux/other: `~/.local/share/gctrl/`
///
/// **Back-compat on macOS**: if the new Application-Support path does not
/// yet exist but the legacy XDG path (`~/.local/share/gctrl/`) does, we
/// return the legacy path so existing installs keep their DB without a
/// manual move. Fresh macOS installs go straight to the Apple-native
/// location. The fallback only triggers when the legacy dir contains a
/// `gctrl.duckdb` — an empty stub doesn't count.
pub fn gctrl_data_dir() -> PathBuf {
    let native = dirs_default_data().join("gctrl");
    let legacy = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/share/gctrl"));
    resolve_data_dir(&native, legacy.as_deref(), cfg!(target_os = "macos"))
}

/// Pure resolver, separated for hermetic tests. Returns `legacy` only when
/// running on macOS, the native path is absent on disk, and the legacy
/// dir holds a `gctrl.duckdb` (i.e. real data, not an empty stub).
fn resolve_data_dir(native: &Path, legacy: Option<&Path>, is_macos: bool) -> PathBuf {
    if is_macos && !native.exists() {
        if let Some(legacy) = legacy {
            if legacy.join("gctrl.duckdb").exists() {
                return legacy.to_path_buf();
            }
        }
    }
    native.to_path_buf()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    pub enabled: bool,
    pub interval_seconds: u64,
    pub device_id: String,
    #[serde(default)]
    pub auto_pull: bool,

    // R2 — DuckDB sync target (telemetry, spans, sessions)
    pub r2_bucket: String,
    pub r2_endpoint: String,
    pub r2_access_key_id: String,
    pub r2_secret_access_key: String,

    // D1 — SQLite sync target (board, tasks, app state)
    // Credentials: CLI flags > env vars (GCTRL_D1_DATABASE_ID, GCTRL_D1_ACCOUNT_ID,
    // GCTRL_D1_API_TOKEN) > config file.
    #[serde(default)]
    pub d1_database_id: String,
    #[serde(default)]
    pub d1_account_id: String,
    #[serde(default)]
    pub d1_api_token: String,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_seconds: 300,
            device_id: String::new(),
            auto_pull: false,
            r2_bucket: String::new(),
            r2_endpoint: String::new(),
            r2_access_key_id: String::new(),
            r2_secret_access_key: String::new(),
            d1_database_id: String::new(),
            d1_account_id: String::new(),
            d1_api_token: String::new(),
        }
    }
}

impl SyncConfig {
    /// Returns true if D1 sync is configured (all three fields non-empty).
    pub fn d1_enabled(&self) -> bool {
        !self.d1_database_id.is_empty()
            && !self.d1_account_id.is_empty()
            && !self.d1_api_token.is_empty()
    }

    /// Returns true if R2 vault sync is configured (all four fields non-empty).
    pub fn r2_enabled(&self) -> bool {
        !self.r2_endpoint.is_empty()
            && !self.r2_bucket.is_empty()
            && !self.r2_access_key_id.is_empty()
            && !self.r2_secret_access_key.is_empty()
    }

    /// Populate D1 + R2 credentials from env vars. Returns a config with
    /// `enabled=true` iff either D1 or R2 is fully configured. Vault sync
    /// (`/api/sync/vault/*`) only needs R2; DuckDB telemetry sync needs D1.
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(v) = std::env::var("GCTRL_D1_DATABASE_ID") {
            cfg.d1_database_id = v;
        }
        if let Ok(v) = std::env::var("GCTRL_D1_ACCOUNT_ID") {
            cfg.d1_account_id = v;
        }
        if let Ok(v) = std::env::var("GCTRL_D1_API_TOKEN") {
            cfg.d1_api_token = v;
        }
        if let Ok(v) = std::env::var("GCTRL_R2_ENDPOINT") {
            cfg.r2_endpoint = v;
        }
        if let Ok(v) = std::env::var("GCTRL_R2_BUCKET") {
            cfg.r2_bucket = v;
        }
        if let Ok(v) = std::env::var("GCTRL_R2_ACCESS_KEY_ID") {
            cfg.r2_access_key_id = v;
        }
        if let Ok(v) = std::env::var("GCTRL_R2_SECRET_ACCESS_KEY") {
            cfg.r2_secret_access_key = v;
        }
        if let Ok(v) = std::env::var("GCTRL_DEVICE_ID") {
            cfg.device_id = v;
        }
        cfg.enabled = cfg.d1_enabled() || cfg.r2_enabled();
        cfg
    }
}

/// External network-driver credentials (Brave Search, Cloudflare Browser Rendering).
/// Populated from env vars at daemon startup; missing fields return 503 from the
/// matching HTTP route.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetConfig {
    #[serde(default)]
    pub brave_api_key: Option<String>,
    #[serde(default)]
    pub cf_account_id: Option<String>,
    #[serde(default)]
    pub cf_api_token: Option<String>,
}

impl NetConfig {
    pub fn from_env() -> Self {
        Self {
            brave_api_key: std::env::var("BRAVE_SEARCH_API_KEY").ok().filter(|s| !s.is_empty()),
            cf_account_id: std::env::var("CF_ACCOUNT_ID").ok().filter(|s| !s.is_empty()),
            cf_api_token: std::env::var("CF_API_TOKEN").ok().filter(|s| !s.is_empty()),
        }
    }

    pub fn cf_browser_enabled(&self) -> bool {
        self.cf_account_id.is_some() && self.cf_api_token.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardrailsConfig {
    pub session_budget_usd: Option<f64>,
    pub max_diff_lines: Option<u32>,
    pub loop_detection_threshold: u32,
    pub blocked_commands: Vec<String>,
    pub allow_raw_sql: bool,
    pub max_query_rows: u32,
    pub blocked_columns: Vec<String>,
}

impl Default for GuardrailsConfig {
    fn default() -> Self {
        Self {
            session_budget_usd: None,
            max_diff_lines: None,
            loop_detection_threshold: 5,
            blocked_commands: vec![
                "rm -rf /".into(),
                "git push --force origin main".into(),
            ],
            allow_raw_sql: false,
            max_query_rows: 1000,
            blocked_columns: vec![],
        }
    }
}

/// Configuration for the kernel scheduler (gctrl-scheduler crate).
///
/// Defaults are tuned for "dozens of jobs firing on the order of minutes-hours,"
/// not "thousands of jobs firing per second." If you need finer-grained polling,
/// drop `poll_interval_secs` — at 5s you'll still wake the runner only ~17k
/// times/day on an idle box.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    pub enabled: bool,
    pub poll_interval_secs: u64,
    /// Cap on schedules dispatched per tick. Prevents a backlog of overdue
    /// jobs from monopolising the runner.
    pub max_per_tick: usize,
    /// Default per-job HTTP timeout in seconds. Individual schedules may
    /// override via `Schedule::timeout_secs`.
    pub default_timeout_secs: u64,
    /// Operator opt-in for `target_kind: exec` schedules. With this `false`
    /// (the default), `POST /api/schedules` rejects exec rows with 400 and
    /// the runner refuses to spawn even if a row sneaks in via direct DB
    /// access. The exec primitive lets a caller run commands as the daemon
    /// user — keep it off until allowlisted commands are set.
    #[serde(default)]
    pub exec_enabled: bool,
    /// Allowlist of argv prefixes for exec schedules. A schedule's `command`
    /// runs only when it starts with every element of one entry, so an entry
    /// names a program and, for an interpreter, the script it runs
    /// (`["/abs/node", "/abs/brief.mjs"]`). Empty = no exec schedules
    /// accepted, even when `exec_enabled` is true. Entries that fail
    /// [`exec_entry_problem`] never match. The create handler, the PATCH
    /// handler and the runner all enforce.
    #[serde(default)]
    pub exec_allowed_commands: Vec<Vec<String>>,
    /// Retention window for `scheduler_runs` rows. The
    /// `_internal.scheduler_runs_gc` routine (lands in PR-2 of M1a)
    /// prunes rows older than this. Per-schedule overrides land alongside
    /// the `schedules.retention_days` column in PR-2; null falls back to
    /// this global.
    ///
    /// Spec: vault/specs/architecture/apps/gctrl-schedule.md § 5.1.
    #[serde(default = "default_run_retention_days")]
    pub run_retention_days: u32,
    /// Soft warning threshold for `scheduler_runs` row count. The runner
    /// emits a `tracing::warn!` once the table exceeds this value so
    /// operators see the signal before disk pressure becomes an issue.
    /// Set very high to disable.
    #[serde(default = "default_run_warn_row_count")]
    pub run_warn_row_count: u32,
    /// The daemon's own port and API token. `http` schedules whose target is
    /// this port on a loopback host carry the token; every other target gets
    /// none. Set by the daemon at startup, never read from or written to a
    /// config file.
    #[serde(skip)]
    pub kernel_self: Option<KernelSelfAuth>,
}

/// The daemon's own listening port plus its API token, for in-process
/// callers that send requests back to the daemon over HTTP.
#[derive(Clone, PartialEq, Eq)]
pub struct KernelSelfAuth {
    pub port: u16,
    pub token: String,
}

impl std::fmt::Debug for KernelSelfAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KernelSelfAuth")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl KernelSelfAuth {
    /// The token to send to `url`, when `url` is plain `http` to a loopback
    /// host on the daemon's own port.
    pub fn token_for(&self, url: &str) -> Option<&str> {
        let rest = url.strip_prefix("http://")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') {
            return None;
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.is_empty() && !p.contains(']') => (h, p.parse::<u16>().ok()?),
            _ => (authority, 80),
        };
        (port == self.port && crate::api_token::is_loopback_host(host))
            .then_some(self.token.as_str())
    }
}

fn default_run_retention_days() -> u32 {
    90
}

fn default_run_warn_row_count() -> u32 {
    100_000
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_secs: 30,
            max_per_tick: 16,
            default_timeout_secs: 60,
            exec_enabled: false,
            exec_allowed_commands: Vec::new(),
            run_retention_days: default_run_retention_days(),
            run_warn_row_count: default_run_warn_row_count(),
            kernel_self: None,
        }
    }
}

/// Programs that run code passed on their own command line (`node -e`,
/// `sh -c`, `python3 -c`, `osascript -e`, ...) or that start another program
/// (`env`, `xargs`, `npx`). An allowlist entry for one of them MUST name the
/// script it runs.
const EXEC_INTERPRETERS: &[&str] = &[
    "node",
    "nodejs",
    "deno",
    "bun",
    "bunx",
    "npx",
    "npm",
    "pnpm",
    "yarn",
    "tsx",
    "ts-node",
    "python",
    "python2",
    "python3",
    "pypy",
    "pypy3",
    "uv",
    "uvx",
    "ruby",
    "perl",
    "php",
    "lua",
    "osascript",
    "bash",
    "sh",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "csh",
    "tcsh",
    "pwsh",
    "env",
    "xargs",
];

/// True when `program`'s file name is an interpreter or a program launcher
/// (see [`EXEC_INTERPRETERS`]); `python3.12` counts as `python3`.
pub fn is_exec_interpreter(program: &str) -> bool {
    let name = Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if EXEC_INTERPRETERS.contains(&name.as_str()) {
        return true;
    }
    name.strip_prefix("python")
        .is_some_and(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// Why an `exec_allowed_commands` entry is unusable, or `None`.
///
/// An entry needs an absolute program path. An interpreter entry also needs
/// the absolute path of the script it runs as its last element: a bare
/// `node` entry would let any schedule run `node -e <code>`.
pub fn exec_entry_problem(entry: &[String]) -> Option<String> {
    let Some(program) = entry.first() else {
        return Some("entry is empty".into());
    };
    if !program.starts_with('/') {
        return Some(format!("program {program:?} is not an absolute path"));
    }
    if is_exec_interpreter(program) {
        let names_script = entry.len() >= 2 && entry.last().is_some_and(|s| s.starts_with('/'));
        if !names_script {
            return Some(format!(
                "{program:?} runs code from its arguments; list the script it runs after it, \
                 for example `{program} /abs/path/to/script`"
            ));
        }
    }
    None
}

/// Parse the `GCTRL_SCHEDULER_EXEC_ALLOWED_PROGRAMS` value into argv
/// prefixes.
///
/// Two forms:
/// - colon-separated entries, each a whitespace-separated argv prefix:
///   `/abs/node /abs/brief.mjs:/opt/homebrew/bin/uber`;
/// - a JSON array of argv arrays, for paths that contain spaces or colons:
///   `[["/abs/node", "/abs/My Scripts/brief.mjs"]]`.
pub fn parse_exec_allowed_commands(raw: &str) -> Result<Vec<Vec<String>>, String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        return serde_json::from_str::<Vec<Vec<String>>>(trimmed)
            .map_err(|e| format!("not a JSON array of argv arrays: {e}"));
    }
    Ok(trimmed
        .split(':')
        .map(|entry| {
            entry
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|argv| !argv.is_empty())
        .collect())
}

impl SchedulerConfig {
    /// Check an exec schedule's `command` against `exec_allowed_commands`.
    ///
    /// `argv[0]` MUST be absolute, and `argv` MUST start with every element
    /// of one usable entry (see [`exec_entry_problem`]).
    pub fn check_exec_command(&self, argv: &[String]) -> Result<(), String> {
        let Some(program) = argv.first() else {
            return Err("command is empty".into());
        };
        if !program.starts_with('/') {
            return Err(format!(
                "argv[0] must be an absolute path (got {program:?}) — relative paths are rejected to prevent $PATH-injection via cwd"
            ));
        }
        let mut usable = self
            .exec_allowed_commands
            .iter()
            .filter(|e| exec_entry_problem(e).is_none())
            .peekable();
        if usable.peek().is_none() {
            return Err("scheduler.exec_allowed_commands is empty (no commands permitted)".into());
        }
        if usable.any(|entry| argv.starts_with(entry)) {
            Ok(())
        } else {
            Err(format!(
                "command {argv:?} does not start with any scheduler.exec_allowed_commands entry \
                 (entries are argv prefixes: program, then the script it runs)"
            ))
        }
    }
}

/// OS-native parent directory under which we place the `gctrl/` data
/// folder. On macOS this is `~/Library/Application Support/` (Apple's File
/// System Programming Guide: "Use Application Support for application
/// data the user does not directly create"). On Linux it is
/// `~/.local/share/` (XDG Base Directory). When `$HOME` is unset we fall
/// back to `/tmp` rather than crashing on early-boot containers.
fn dirs_default_data() -> PathBuf {
    let Some(home) = std::env::var_os("HOME") else {
        return PathBuf::from("/tmp");
    };
    let home = PathBuf::from(home);
    #[cfg(target_os = "macos")]
    {
        home.join("Library/Application Support")
    }
    #[cfg(not(target_os = "macos"))]
    {
        home.join(".local/share")
    }
}

impl GctlConfig {
    pub fn config_path() -> PathBuf {
        if let Some(home) = std::env::var_os("HOME") {
            PathBuf::from(home).join(".config/gctrl/config.toml")
        } else {
            PathBuf::from("/tmp/gctrl/config.toml")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let cfg = GctlConfig::default();
        assert_eq!(cfg.otel.listen_port, 4318);
        assert_eq!(cfg.proxy.listen_port, 8080);
        assert_eq!(cfg.storage.retention_days, 30);
        assert!(!cfg.guardrails.allow_raw_sql);
        assert_eq!(cfg.guardrails.loop_detection_threshold, 5);
        assert_eq!(cfg.guardrails.max_query_rows, 1000);
    }

    #[test]
    fn config_serialization_roundtrip() {
        let cfg = GctlConfig::default();
        let json = serde_json::to_string(&cfg).unwrap();
        let parsed: GctlConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.otel.listen_port, cfg.otel.listen_port);
    }

    #[test]
    fn sync_config_defaults_to_disabled() {
        let cfg = SyncConfig::default();
        assert!(!cfg.enabled);
        assert!(cfg.r2_bucket.is_empty());
    }

    #[test]
    fn scheduler_defaults_enabled_30s() {
        let cfg = SchedulerConfig::default();
        assert!(cfg.enabled);
        assert_eq!(cfg.poll_interval_secs, 30);
        assert_eq!(cfg.max_per_tick, 16);
        assert_eq!(cfg.default_timeout_secs, 60);
        assert_eq!(cfg.run_retention_days, 90);
        assert_eq!(cfg.run_warn_row_count, 100_000);
    }

    #[test]
    fn scheduler_config_serde_round_trips_retention_fields() {
        let cfg = SchedulerConfig {
            run_retention_days: 30,
            run_warn_row_count: 250_000,
            ..SchedulerConfig::default()
        };
        let s = serde_json::to_string(&cfg).unwrap();
        let parsed: SchedulerConfig = serde_json::from_str(&s).unwrap();
        assert_eq!(parsed.run_retention_days, 30);
        assert_eq!(parsed.run_warn_row_count, 250_000);
    }

    /// New retention fields MUST stay back-compat: configs written before
    /// they existed (no `run_retention_days` / `run_warn_row_count` keys)
    /// MUST round-trip via the serde defaults.
    #[test]
    fn scheduler_config_back_compat_missing_retention_fields() {
        // Config from a pre-M1a installation — keys were never written.
        let legacy = r#"{
            "enabled": true,
            "poll_interval_secs": 30,
            "max_per_tick": 16,
            "default_timeout_secs": 60
        }"#;
        let parsed: SchedulerConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.run_retention_days, 90);
        assert_eq!(parsed.run_warn_row_count, 100_000);
    }

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn exec_allowlist_parses_colon_and_json_forms() {
        let parsed =
            parse_exec_allowed_commands("/n/node /s/brief.mjs:/opt/homebrew/bin/uber").unwrap();
        assert_eq!(
            parsed,
            vec![
                argv(&["/n/node", "/s/brief.mjs"]),
                argv(&["/opt/homebrew/bin/uber"])
            ]
        );
        let parsed =
            parse_exec_allowed_commands(r#"[["/n/node", "/My Scripts/a:b.mjs"]]"#).unwrap();
        assert_eq!(parsed, vec![argv(&["/n/node", "/My Scripts/a:b.mjs"])]);
        assert!(parse_exec_allowed_commands("[not json").is_err());
        assert!(parse_exec_allowed_commands("::").unwrap().is_empty());
    }

    #[test]
    fn exec_allowlist_refuses_bare_interpreters() {
        for bare in [
            "/usr/bin/node",
            "/bin/sh",
            "/usr/bin/python3.12",
            "/usr/bin/osascript",
            "/usr/bin/env",
        ] {
            let problem = exec_entry_problem(&argv(&[bare])).expect(bare);
            assert!(problem.contains("script"), "{problem}");
        }
        // An interpreter followed by a flag still runs caller code.
        assert!(exec_entry_problem(&argv(&["/usr/bin/node", "-e"])).is_some());
        assert!(exec_entry_problem(&argv(&["node", "/s/a.mjs"])).is_some());
        assert!(exec_entry_problem(&[]).is_some());
        assert_eq!(
            exec_entry_problem(&argv(&["/usr/bin/node", "/s/a.mjs"])),
            None
        );
        assert_eq!(exec_entry_problem(&argv(&["/opt/homebrew/bin/uber"])), None);
        assert_eq!(
            exec_entry_problem(&argv(&["/bin/uv", "run", "/s/a.py"])),
            None
        );
    }

    #[test]
    fn exec_command_matches_whole_argv_prefix() {
        let cfg = SchedulerConfig {
            exec_enabled: true,
            exec_allowed_commands: vec![
                argv(&["/usr/bin/node", "/s/brief.mjs"]),
                argv(&["/usr/bin/node"]),
                argv(&["/opt/homebrew/bin/uber"]),
            ],
            ..SchedulerConfig::default()
        };
        assert!(cfg
            .check_exec_command(&argv(&["/usr/bin/node", "/s/brief.mjs"]))
            .is_ok());
        assert!(cfg
            .check_exec_command(&argv(&["/usr/bin/node", "/s/brief.mjs", "--day", "1"]))
            .is_ok());
        assert!(cfg
            .check_exec_command(&argv(&["/opt/homebrew/bin/uber", "run-daily"]))
            .is_ok());
        // The bare `node` entry never matches, so inline code is refused.
        assert!(cfg
            .check_exec_command(&argv(&["/usr/bin/node", "-e", "1"]))
            .is_err());
        assert!(cfg
            .check_exec_command(&argv(&["/usr/bin/node", "/s/other.mjs"]))
            .is_err());
        assert!(cfg.check_exec_command(&argv(&["/usr/bin/node"])).is_err());
        assert!(cfg
            .check_exec_command(&argv(&["node", "/s/brief.mjs"]))
            .is_err());
        assert!(cfg.check_exec_command(&[]).is_err());

        let only_bare = SchedulerConfig {
            exec_allowed_commands: vec![argv(&["/usr/bin/node"])],
            ..SchedulerConfig::default()
        };
        let err = only_bare
            .check_exec_command(&argv(&["/usr/bin/node", "-e", "1"]))
            .unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }

    #[test]
    fn kernel_self_token_only_for_own_loopback_port() {
        let auth = KernelSelfAuth {
            port: 4318,
            token: "secret-token".into(),
        };
        for url in [
            "http://127.0.0.1:4318/api/schedules/runs?before=x",
            "http://localhost:4318/api",
            "http://[::1]:4318/api",
        ] {
            assert_eq!(auth.token_for(url), Some("secret-token"), "{url}");
        }
        for url in [
            "http://127.0.0.1:4319/v1/chat/completions",
            "https://127.0.0.1:4318/api",
            "http://example.com:4318/api",
            "http://127.0.0.1.example.com:4318/api",
            "http://user@127.0.0.1:4318/api",
            "http://127.0.0.1/api",
        ] {
            assert_eq!(auth.token_for(url), None, "{url}");
        }
        assert!(!format!("{auth:?}").contains("secret-token"));
        assert!(SchedulerConfig::default().kernel_self.is_none());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_default_data_dir_is_application_support() {
        let p = dirs_default_data();
        assert!(
            p.ends_with("Library/Application Support"),
            "expected Application Support on macOS, got {p:?}"
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn non_macos_default_data_dir_is_xdg() {
        let p = dirs_default_data();
        assert!(
            p.ends_with(".local/share"),
            "expected XDG path on Linux, got {p:?}"
        );
    }

    #[test]
    fn resolve_picks_native_when_native_exists() {
        let dir = tempfile::tempdir().unwrap();
        let native = dir.path().join("Library/Application Support/gctrl");
        std::fs::create_dir_all(&native).unwrap();
        let legacy = dir.path().join(".local/share/gctrl");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("gctrl.duckdb"), b"").unwrap();

        assert_eq!(resolve_data_dir(&native, Some(&legacy), true), native);
    }

    #[test]
    fn resolve_falls_back_to_legacy_on_macos_when_native_missing() {
        let dir = tempfile::tempdir().unwrap();
        let native = dir.path().join("Library/Application Support/gctrl");
        let legacy = dir.path().join(".local/share/gctrl");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("gctrl.duckdb"), b"").unwrap();

        assert_eq!(resolve_data_dir(&native, Some(&legacy), true), legacy);
    }

    #[test]
    fn resolve_ignores_legacy_when_it_has_no_duckdb() {
        // An empty stub directory must not count — distinguishes a real
        // prior install from an accidentally-created empty path.
        let dir = tempfile::tempdir().unwrap();
        let native = dir.path().join("Library/Application Support/gctrl");
        let legacy = dir.path().join(".local/share/gctrl");
        std::fs::create_dir_all(&legacy).unwrap();

        assert_eq!(resolve_data_dir(&native, Some(&legacy), true), native);
    }

    #[test]
    fn resolve_never_falls_back_off_macos() {
        // Linux must always use XDG, never reach for an alternate path.
        let dir = tempfile::tempdir().unwrap();
        let native = dir.path().join(".local/share/gctrl");
        let alt = dir.path().join("Library/Application Support/gctrl");
        std::fs::create_dir_all(&alt).unwrap();
        std::fs::write(alt.join("gctrl.duckdb"), b"").unwrap();

        assert_eq!(resolve_data_dir(&native, Some(&alt), false), native);
    }
}
