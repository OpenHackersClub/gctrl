//! Start a new run: the projects a run can start in, and the first-prompt
//! files the launch command reads. Rules: spec § Start a run.

use crate::model::{AgentRun, Harness};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The longest first prompt, in bytes, after trimming.
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;

/// Prompt files older than this are deleted when the next run starts.
const PROMPT_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const PROMPT_PREFIX: &str = "prompt-";

/// A project a new run can start in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartProject {
    pub key: String,
    /// The project's main Git checkout; the new run's working directory.
    pub dir: String,
    /// The newest `updated_at` of the project's runs.
    pub updated_at: String,
    pub runs: usize,
    pub live: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StartOptions {
    /// Newest activity first.
    pub projects: Vec<StartProject>,
    /// Harnesses that start a run with a first prompt.
    pub harnesses: Vec<Harness>,
}

/// One project per key, taken from `runs` (newest first, as the index keeps
/// them). A project's directory is the newest run's checkout that still
/// exists; a project with none is left out.
pub fn options(runs: &[AgentRun]) -> StartOptions {
    let mut order: Vec<&str> = Vec::new();
    let mut by_key: HashMap<&str, StartProject> = HashMap::new();
    let mut exists: HashMap<&str, bool> = HashMap::new();
    for r in runs {
        let key = r.project_key.as_str();
        let checkout = r
            .checkout
            .as_deref()
            .filter(|c| *exists.entry(c).or_insert_with(|| Path::new(c).is_dir()));
        match by_key.get_mut(key) {
            Some(p) => {
                p.runs += 1;
                p.live += usize::from(r.live.is_some());
                if p.dir.is_empty() {
                    if let Some(c) = checkout {
                        p.dir = c.to_string();
                    }
                }
            }
            None => {
                order.push(key);
                by_key.insert(
                    key,
                    StartProject {
                        key: key.to_string(),
                        dir: checkout.unwrap_or_default().to_string(),
                        updated_at: r.updated_at.clone(),
                        runs: 1,
                        live: usize::from(r.live.is_some()),
                    },
                );
            }
        }
    }
    let projects = order
        .into_iter()
        .filter_map(|k| by_key.remove(k))
        .filter(|p| !p.dir.is_empty())
        .collect();
    StartOptions {
        projects,
        harnesses: Harness::ALL
            .into_iter()
            .filter(|h| h.start_argv().is_some())
            .collect(),
    }
}

/// Why a first prompt is refused.
#[derive(Debug, PartialEq)]
pub enum PromptError {
    TooLong,
    Nul,
}

/// The prompt as the harness receives it: trimmed, at most
/// [`MAX_PROMPT_BYTES`], without NUL (a shell argument cannot carry one).
pub fn check_prompt(prompt: &str) -> Result<&str, PromptError> {
    let p = prompt.trim();
    if p.len() > MAX_PROMPT_BYTES {
        return Err(PromptError::TooLong);
    }
    if p.contains('\0') {
        return Err(PromptError::Nul);
    }
    Ok(p)
}

/// Write `prompt` to a new file under `dir`, readable only by the user, and
/// delete prompt files older than 7 days. Returns the file's path.
pub fn write_prompt(dir: &Path, prompt: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    prune(dir, SystemTime::now());
    // tempfile creates the file with mode 0600 and a random name.
    let mut file = tempfile::Builder::new()
        .prefix(PROMPT_PREFIX)
        .suffix(".txt")
        .tempfile_in(dir)?;
    file.write_all(prompt.as_bytes())?;
    let (_, path) = file.keep().map_err(|e| e.error)?;
    Ok(path)
}

fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > PROMPT_TTL);
        if old && e.file_name().to_string_lossy().starts_with(PROMPT_PREFIX) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{LiveInfo, LiveStatus, RunState};

    fn run(key: &str, checkout: Option<&str>, updated: &str, live: bool) -> AgentRun {
        AgentRun {
            id: format!("claude:{key}-{updated}"),
            harness: Harness::ClaudeCode,
            native_id: "x".into(),
            title: "t".into(),
            name: None,
            project_key: key.into(),
            cwd: "/w".into(),
            cwd_exists: true,
            worktree: None,
            checkout: checkout.map(str::to_string),
            git_branch: None,
            goal: None,
            progress: None,
            map: None,
            links: None,
            last_prompt: None,
            pr: None,
            cost_usd: None,
            tokens: None,
            model: None,
            started_at: updated.into(),
            updated_at: updated.into(),
            headless: false,
            archived: false,
            stale: false,
            live: live.then_some(LiveInfo {
                pid: 1,
                tty: None,
                status: LiveStatus::Idle,
            }),
            state: RunState::Idle,
            resume_command: None,
        }
    }

    #[test]
    fn one_project_per_key_with_its_newest_existing_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let api = tmp.path().join("api");
        let web = tmp.path().join("web");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        let (api, web) = (api.to_str().unwrap(), web.to_str().unwrap());
        let runs = vec![
            // Newest api run's checkout is gone: the next one supplies the dir.
            run("api", Some("/gone/api"), "2026-12-01T10:00:00Z", true),
            run("web", Some(web), "2026-12-01T09:00:00Z", false),
            run("api", Some(api), "2026-11-30T09:00:00Z", false),
            run("scratch", None, "2026-11-29T09:00:00Z", false),
        ];
        let got = options(&runs);
        assert_eq!(
            got.projects,
            vec![
                StartProject {
                    key: "api".into(),
                    dir: api.into(),
                    updated_at: "2026-12-01T10:00:00Z".into(),
                    runs: 2,
                    live: 1,
                },
                StartProject {
                    key: "web".into(),
                    dir: web.into(),
                    updated_at: "2026-12-01T09:00:00Z".into(),
                    runs: 1,
                    live: 0,
                },
            ]
        );
        assert_eq!(got.harnesses, vec![Harness::ClaudeCode, Harness::Codex]);
    }

    #[test]
    fn prompts_are_trimmed_and_bounded() {
        assert_eq!(check_prompt("  fix the build \n"), Ok("fix the build"));
        assert_eq!(check_prompt(""), Ok(""));
        assert_eq!(
            check_prompt(&"a".repeat(MAX_PROMPT_BYTES + 1)),
            Err(PromptError::TooLong)
        );
        assert_eq!(check_prompt("a\0b"), Err(PromptError::Nul));
    }

    #[test]
    fn writes_private_prompt_files_and_prunes_old_ones() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("agent-prompts");
        let first = write_prompt(&dir, "first").unwrap();
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&first), 0o600);
        assert_eq!(mode(&dir), 0o700);
        assert!(first
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(PROMPT_PREFIX));

        let other = dir.join("notes.txt");
        std::fs::write(&other, "kept").unwrap();
        // Eight days on, both files are past the TTL; only prompt files go.
        prune(
            &dir,
            SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60),
        );
        assert!(!first.exists());
        assert!(other.exists());
    }
}
