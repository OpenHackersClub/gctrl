//! Antigravity CLI (`agy`) reader: `conversation_summaries` in
//! `<home>/conversation_summaries.db` (default `~/.gemini/antigravity-cli`),
//! prompts from `<home>/history.jsonl`, and the `presence/<id>.lock` files a
//! running `agy` holds open.
//!
//! A row with a `parent_conversation_id` is a sub-agent of that conversation.
//! It is not a run of its own: it folds into its top-level ancestor, which
//! reads as busy while any descendant runs and holds the newest update time.
//! The databases open through [`crate::sqlite_ro`]; the reader never writes.

use crate::adapter::{match_processes, Adapter, Candidate, RunRecord, ScanCtx};
use crate::model::{Harness, LiveInfo, LiveStatus};
use crate::procs::{self, Proc};
use crate::sqlite_ro::{columns, open};
use crate::text::{clip, is_human_prompt};
use chrono::{DateTime, Datelike, Utc};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Bytes read from the end of `history.jsonl`.
const HISTORY_TAIL: u64 = 1 << 20;

/// One `conversation_summaries` row.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Conversation {
    pub id: String,
    pub title: Option<String>,
    pub preview: Option<String>,
    pub cwd: Option<String>,
    pub updated: Option<DateTime<Utc>>,
    pub last_input: Option<DateTime<Utc>>,
    /// `status` is `CASCADE_RUN_STATUS_RUNNING` and the run was not killed.
    pub running: bool,
    pub parent: Option<String>,
}

/// A store time: `2026-12-10 16:12:18.427911+00:00`. The unset value
/// (`0001-01-01 00:00:00+00:00`) reads as `None`.
pub fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    let t = s.trim().replacen(' ', "T", 1);
    let at = crate::adapter::parse_ts(&t)?;
    (at.year() > 1970).then_some(at)
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Decode `%XX` escapes; invalid escapes stay as written.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h << 4 | l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The first `file://` URI of a `workspace_uris` JSON array, as a path.
pub fn workspace_cwd(json: &str) -> Option<String> {
    let uris: Vec<String> = serde_json::from_str(json).ok()?;
    uris.iter().find_map(|u| {
        let rest = u.strip_prefix("file://")?;
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let path = percent_decode(rest);
        (path.starts_with('/') && !path.contains('\0')).then_some(path)
    })
}

/// Every conversation row.
pub fn read_conversations(db: &Path) -> rusqlite::Result<Vec<Conversation>> {
    let c = open(db)?;
    let cols = columns(&c, "conversation_summaries")?;
    let opt = |n: &str| {
        if cols.iter().any(|c| c == n) {
            n.to_string()
        } else {
            "NULL".to_string()
        }
    };
    let sql = format!(
        "SELECT conversation_id, {title}, {preview}, {uris}, {modified}, {input}, {status}, \
           {killed}, {parent} FROM conversation_summaries",
        title = opt("title"),
        preview = opt("preview"),
        uris = opt("workspace_uris"),
        modified = opt("last_modified_time"),
        input = opt("last_user_input_time"),
        status = opt("status"),
        killed = opt("killed"),
        parent = opt("parent_conversation_id"),
    );
    let mut stmt = c.prepare(&sql)?;
    let text = |v: Option<String>| v.filter(|t| !t.trim().is_empty());
    let rows = stmt.query_map([], |r| {
        let killed = r.get::<_, Option<f64>>(7)?.unwrap_or(0.0) != 0.0;
        let status: Option<String> = r.get(6)?;
        Ok(Conversation {
            id: r.get(0)?,
            title: text(r.get(1)?).map(|t| clip(&t, 120)),
            preview: text(r.get(2)?).map(|t| clip(&t, 120)),
            cwd: r
                .get::<_, Option<String>>(3)?
                .and_then(|u| workspace_cwd(&u)),
            updated: r.get::<_, Option<String>>(4)?.and_then(|t| parse_time(&t)),
            last_input: r.get::<_, Option<String>>(5)?.and_then(|t| parse_time(&t)),
            running: !killed && status.as_deref() == Some("CASCADE_RUN_STATUS_RUNNING"),
            parent: text(r.get(8)?),
        })
    })?;
    rows.collect()
}

/// What `history.jsonl` records about one conversation's prompts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PromptInfo {
    pub first_ms: i64,
    pub last_ms: i64,
    pub last_prompt: Option<String>,
}

/// Prompts per conversation from the tail of `history.jsonl`. Entries
/// without a `conversationId` and slash commands are skipped.
pub fn read_history(path: &Path) -> HashMap<String, PromptInfo> {
    let mut out = HashMap::new();
    let Ok(mut f) = std::fs::File::open(path) else {
        return out;
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(HISTORY_TAIL);
    let mut buf = Vec::new();
    if f.seek(SeekFrom::Start(start)).is_err() || f.read_to_end(&mut buf).is_err() {
        return out;
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        lines.next(); // a partial first line
    }
    for line in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let (Some(id), Some(display), Some(ts)) = (
            v.get("conversationId").and_then(|x| x.as_str()),
            v.get("display").and_then(|x| x.as_str()),
            v.get("timestamp").and_then(|x| x.as_i64()),
        ) else {
            continue;
        };
        if v.get("type").and_then(|x| x.as_str()) == Some("slash_command") {
            continue;
        }
        let e: &mut PromptInfo = out.entry(id.to_string()).or_insert(PromptInfo {
            first_ms: ts,
            last_ms: i64::MIN,
            last_prompt: None,
        });
        e.first_ms = e.first_ms.min(ts);
        if ts >= e.last_ms && is_human_prompt(display) {
            e.last_ms = ts;
            e.last_prompt = Some(clip(display, 200));
        }
    }
    out
}

/// A top-level conversation with what its sub-agents add.
#[derive(Debug, Clone)]
pub struct Folded<'a> {
    pub conv: &'a Conversation,
    /// This conversation or a descendant is running.
    pub busy: bool,
    pub updated: Option<DateTime<Utc>>,
    /// Ids of every descendant.
    pub descendants: Vec<&'a str>,
}

/// Top-level conversations: those with no parent row in the table. A
/// sub-agent folds into its top-level ancestor.
pub fn fold(convs: &[Conversation]) -> Vec<Folded<'_>> {
    let by_id: HashMap<&str, &Conversation> = convs.iter().map(|c| (c.id.as_str(), c)).collect();
    fn top_of<'a>(by_id: &HashMap<&str, &'a Conversation>, c: &'a Conversation) -> &'a str {
        let mut cur = c;
        for _ in 0..64 {
            match cur.parent.as_deref().and_then(|p| by_id.get(p)) {
                Some(p) => cur = p,
                None => break,
            }
        }
        &cur.id
    }
    let mut out: Vec<Folded> = convs
        .iter()
        .filter(|c| !c.parent.as_deref().is_some_and(|p| by_id.contains_key(p)))
        .map(|c| Folded {
            conv: c,
            busy: c.running,
            updated: c.updated,
            descendants: Vec::new(),
        })
        .collect();
    let index: HashMap<&str, usize> = out
        .iter()
        .enumerate()
        .map(|(i, f)| (f.conv.id.as_str(), i))
        .collect();
    for c in convs.iter().filter(|c| c.parent.is_some()) {
        let top = top_of(&by_id, c);
        let Some(&i) = index.get(top) else { continue };
        if top == c.id {
            continue;
        }
        let f = &mut out[i];
        f.busy |= c.running;
        f.updated = f.updated.max(c.updated);
        f.descendants.push(&c.id);
    }
    out
}

/// Attribute `agy` processes to runs. A process that holds
/// `presence/<id>.lock` open runs conversation `<id>`, tty or not. A process
/// left over belongs to the run whose id its argv names, else to the newest
/// unclaimed run in its working directory ([`match_processes`]).
pub fn attribute(
    cands: &[Candidate<'_>],
    procs: &HashMap<u32, Proc>,
    open_files: impl FnOnce(&[u32]) -> HashMap<u32, Vec<String>>,
    cwds: impl FnOnce(&[u32]) -> HashMap<u32, String>,
) -> HashMap<String, u32> {
    let mut agy: Vec<&Proc> = procs.values().filter(|p| procs::is_agy_cli(p)).collect();
    agy.sort_by_key(|p| p.pid);
    if agy.is_empty() {
        return HashMap::new();
    }
    let pids: Vec<u32> = agy.iter().map(|p| p.pid).collect();
    let files = open_files(&pids);
    let run_of: HashMap<&str, &str> = cands.iter().map(|c| (c.alias, c.run)).collect();
    let mut claimed: HashMap<String, u32> = HashMap::new();
    let mut holders: HashSet<u32> = HashSet::new();
    for pid in &pids {
        for name in files.get(pid).into_iter().flatten() {
            let path = Path::new(name);
            let in_presence = path
                .parent()
                .and_then(|d| d.file_name())
                .is_some_and(|d| d == "presence");
            let id = path.file_name().and_then(|f| f.to_str());
            let Some(run) = in_presence
                .then_some(id)
                .flatten()
                .and_then(|f| f.strip_suffix(".lock"))
                .and_then(|id| run_of.get(id))
            else {
                continue;
            };
            claimed.entry((*run).to_string()).or_insert(*pid);
            holders.insert(*pid);
        }
    }
    let rest: HashMap<u32, Proc> = agy
        .iter()
        .filter(|p| !holders.contains(&p.pid))
        .map(|p| (p.pid, (*p).clone()))
        .collect();
    if !rest.is_empty() {
        let open: Vec<Candidate> = cands
            .iter()
            .filter(|c| !claimed.contains_key(c.run))
            .cloned()
            .collect();
        claimed.extend(match_processes(&open, &rest, procs::is_agy_cli, cwds));
    }
    claimed
}

/// Whether argv runs `agy` in print mode, which has no terminal session.
fn is_print_mode(command: &str) -> bool {
    command
        .split_whitespace()
        .any(|t| matches!(t, "-p" | "--print" | "--prompt"))
}

/// Antigravity adapter over `<home>`.
pub struct AntigravityAdapter {
    home: PathBuf,
    /// Working directory for conversations that recorded none.
    fallback_cwd: String,
    open_files: fn(&[u32]) -> HashMap<u32, Vec<String>>,
    cwds: fn(&[u32]) -> HashMap<u32, String>,
}

impl AntigravityAdapter {
    pub fn new(home: PathBuf, fallback_cwd: String) -> Self {
        Self {
            home,
            fallback_cwd,
            open_files: procs::open_files,
            cwds: procs::cwds,
        }
    }

    #[cfg(test)]
    fn with_probes(
        mut self,
        open_files: fn(&[u32]) -> HashMap<u32, Vec<String>>,
        cwds: fn(&[u32]) -> HashMap<u32, String>,
    ) -> Self {
        self.open_files = open_files;
        self.cwds = cwds;
        self
    }
}

impl Adapter for AntigravityAdapter {
    fn harness(&self) -> Harness {
        Harness::Antigravity
    }

    fn scan(&mut self, ctx: &ScanCtx<'_>) -> Vec<RunRecord> {
        let db = self.home.join("conversation_summaries.db");
        if !db.is_file() {
            return Vec::new();
        }
        let convs = read_conversations(&db).unwrap_or_else(|e| {
            tracing::warn!(db = %db.display(), error = %e, "antigravity conversations unreadable");
            Vec::new()
        });
        let history = read_history(&self.home.join("history.jsonl"));
        let folded = fold(&convs);
        let cwd_of = |f: &Folded| {
            f.conv
                .cwd
                .clone()
                .unwrap_or_else(|| self.fallback_cwd.clone())
        };
        let updated_of = |f: &Folded| {
            f.updated
                .or(f.conv.last_input)
                .or_else(|| {
                    let ms = history.get(&f.conv.id)?.last_ms;
                    (ms > 0).then(|| crate::adapter::from_ms(ms))
                })
                .unwrap_or_default()
        };
        let cwds: Vec<String> = folded.iter().map(cwd_of).collect();
        let mut cands = Vec::new();
        for (f, cwd) in folded.iter().zip(&cwds) {
            let updated_ms = updated_of(f).timestamp_millis();
            for alias in std::iter::once(f.conv.id.as_str()).chain(f.descendants.iter().copied()) {
                cands.push(Candidate {
                    alias,
                    run: &f.conv.id,
                    cwd,
                    updated_ms,
                    interactive: true,
                });
            }
        }
        let live = attribute(&cands, ctx.procs, self.open_files, self.cwds);

        folded
            .iter()
            .zip(cwds)
            .map(|(f, cwd)| {
                let updated = updated_of(f);
                let prompts = history.get(&f.conv.id);
                let mut r = RunRecord::new(Harness::Antigravity, f.conv.id.clone(), cwd, updated);
                if let Some(p) = prompts.filter(|p| p.first_ms > 0) {
                    r.started = crate::adapter::from_ms(p.first_ms).min(updated);
                }
                r.last_prompt = prompts.and_then(|p| p.last_prompt.clone());
                r.title = f
                    .conv
                    .title
                    .clone()
                    .or_else(|| f.conv.preview.clone())
                    .or_else(|| r.last_prompt.clone())
                    .unwrap_or_else(|| "(untitled)".into());
                r.name = f.conv.title.clone();
                let proc = live.get(&f.conv.id).and_then(|pid| ctx.procs.get(pid));
                r.headless = proc.is_some_and(|p| p.tty.is_none() || is_print_mode(&p.command));
                r.live = proc.map(|p| LiveInfo {
                    pid: p.pid,
                    tty: p.tty.clone(),
                    status: if f.busy {
                        LiveStatus::Busy
                    } else {
                        LiveStatus::Idle
                    },
                });
                r
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    const TOP: &str = "11111111-1111-4111-8111-111111111111";
    const RUNNING: &str = "22222222-2222-4222-8222-222222222222";
    const KILLED: &str = "33333333-3333-4333-8333-333333333333";
    const UNSET: &str = "44444444-4444-4444-8444-444444444444";
    const CHILD: &str = "55555555-5555-4555-8555-555555555555";
    const GRANDCHILD: &str = "66666666-6666-4666-8666-666666666666";

    fn make_home(dir: &Path) {
        let c = Connection::open(dir.join("conversation_summaries.db")).unwrap();
        c.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE conversation_summaries (conversation_id text PRIMARY KEY, title text,
               preview text, step_count integer, last_modified_time datetime, workspace_uris text,
               status text, source text, project_id text, agent_name text,
               parent_conversation_id text, nesting_depth integer, battle_id text,
               winning_conversation_id text, not_fully_idle numeric, killed numeric,
               last_user_input_time datetime, last_user_input_step_index integer,
               app_data_dir text, raw_summary blob, group_id text);",
        )
        .unwrap();
        let row = |id: &str,
                   title: &str,
                   preview: &str,
                   at: &str,
                   uris: &str,
                   status: &str,
                   killed: i64,
                   parent: &str| {
            c.execute(
                "INSERT INTO conversation_summaries (conversation_id, title, preview, \
                   last_modified_time, workspace_uris, status, killed, parent_conversation_id, \
                   last_user_input_time) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'0001-01-01 00:00:00+00:00')",
                rusqlite::params![id, title, preview, at, uris, status, killed, parent],
            )
            .unwrap();
        };
        let idle = "CASCADE_RUN_STATUS_IDLE";
        let run = "CASCADE_RUN_STATUS_RUNNING";
        row(
            TOP,
            "Fix login",
            "ignored preview",
            "2026-12-10 16:12:18.427911+00:00",
            r#"["file:///w/my%20api","file:///w/other"]"#,
            idle,
            0,
            "",
        );
        row(
            RUNNING,
            "",
            "Refactor the parser",
            "2026-12-10 17:00:00.000000+00:00",
            r#"["file:///w/web"]"#,
            run,
            0,
            "",
        );
        row(
            KILLED,
            "Cancelled run",
            "",
            "2026-12-09 09:00:00+00:00",
            r#"["file:///w/web"]"#,
            run,
            1,
            "",
        );
        row(
            UNSET,
            "",
            "",
            "0001-01-01 00:00:00+00:00",
            "[]",
            idle,
            0,
            "",
        );
        row(
            CHILD,
            "",
            "sub task",
            "2026-12-10 18:00:00+00:00",
            r#"["file:///w/my%20api"]"#,
            run,
            0,
            TOP,
        );
        row(
            GRANDCHILD,
            "",
            "",
            "2026-12-10 18:30:00+00:00",
            r#"["file:///w/my%20api"]"#,
            idle,
            0,
            CHILD,
        );
        drop(c);
        let history = [
            format!(
                r#"{{"display":"first ask","timestamp":1796900000000,"workspace":"/w","conversationId":"{TOP}"}}"#
            ),
            format!(
                r#"{{"display":"/model","timestamp":1796910000000,"workspace":"/w","conversationId":"{TOP}","type":"slash_command"}}"#
            ),
            format!(
                r#"{{"display":"add a test","timestamp":1796905000000,"workspace":"/w","conversationId":"{TOP}"}}"#
            ),
            r#"{"display":"no conversation","timestamp":1796905000001,"workspace":"/w"}"#.into(),
            "not json".into(),
        ]
        .join("\n");
        std::fs::write(dir.join("history.jsonl"), history).unwrap();
    }

    #[test]
    fn parses_store_times() {
        let at = parse_time("2026-12-10 16:12:18.427911+00:00").unwrap();
        assert_eq!(at.to_rfc3339(), "2026-12-10T16:12:18.427911+00:00");
        assert_eq!(parse_time("0001-01-01 00:00:00+00:00"), None);
        assert_eq!(parse_time(""), None);
        assert_eq!(
            parse_time("2026-12-10T01:00:00Z").unwrap().timestamp(),
            1796864400
        );
    }

    #[test]
    fn decodes_the_first_file_uri() {
        assert_eq!(
            workspace_cwd(r#"["file:///w/my%20api","file:///w/b"]"#).as_deref(),
            Some("/w/my api")
        );
        assert_eq!(
            workspace_cwd(r#"["vscode-remote://x/y","file://localhost/w/%C3%A9"]"#).as_deref(),
            Some("/w/é")
        );
        assert_eq!(workspace_cwd("[]"), None);
        assert_eq!(workspace_cwd("not json"), None);
        assert_eq!(
            workspace_cwd(r#"["file:///w/%zz%4"]"#).as_deref(),
            Some("/w/%zz%4")
        );
    }

    #[test]
    fn reads_rows_and_folds_sub_agents() {
        let tmp = tempfile::tempdir().unwrap();
        make_home(tmp.path());
        let convs = read_conversations(&tmp.path().join("conversation_summaries.db")).unwrap();
        assert_eq!(convs.len(), 6);
        let by = |id: &str| convs.iter().find(|c| c.id == id).unwrap();
        assert_eq!(by(TOP).cwd.as_deref(), Some("/w/my api"));
        assert_eq!(by(TOP).title.as_deref(), Some("Fix login"));
        assert_eq!(by(RUNNING).title, None);
        assert_eq!(by(RUNNING).preview.as_deref(), Some("Refactor the parser"));
        assert!(by(RUNNING).running);
        assert!(!by(KILLED).running, "a killed run is not running");
        assert_eq!(by(UNSET).updated, None);
        assert_eq!(by(UNSET).cwd, None);

        let folded = fold(&convs);
        let mut ids: Vec<_> = folded.iter().map(|f| f.conv.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec![TOP, RUNNING, KILLED, UNSET]);
        let top = folded.iter().find(|f| f.conv.id == TOP).unwrap();
        assert!(top.busy, "a running sub-agent keeps its parent busy");
        assert_eq!(top.updated, by(GRANDCHILD).updated);
        assert_eq!(top.descendants.len(), 2);
        let killed = folded.iter().find(|f| f.conv.id == KILLED).unwrap();
        assert!(!killed.busy);
    }

    #[test]
    fn a_sub_agent_with_no_parent_row_is_its_own_run() {
        let conv = |id: &str, parent: Option<&str>| Conversation {
            id: id.into(),
            parent: parent.map(str::to_string),
            ..Default::default()
        };
        let convs = vec![conv("a", Some("gone")), conv("b", Some("a"))];
        let folded = fold(&convs);
        assert_eq!(folded.len(), 1);
        assert_eq!(folded[0].conv.id, "a");
        assert_eq!(folded[0].descendants, vec!["b"]);
    }

    #[test]
    fn history_gives_prompts_and_start() {
        let tmp = tempfile::tempdir().unwrap();
        make_home(tmp.path());
        let h = read_history(&tmp.path().join("history.jsonl"));
        let p = &h[TOP];
        assert_eq!(p.first_ms, 1796900000000);
        assert_eq!(p.last_prompt.as_deref(), Some("add a test"));
        assert_eq!(h.len(), 1);
    }

    fn proc(pid: u32, tty: Option<&str>, command: &str) -> Proc {
        Proc {
            pid,
            ppid: 1,
            lstart: "x".into(),
            tty: tty.map(str::to_string),
            command: command.into(),
        }
    }

    fn table(ps: Vec<Proc>) -> HashMap<u32, Proc> {
        ps.into_iter().map(|p| (p.pid, p)).collect()
    }

    fn cand<'a>(id: &'a str, cwd: &'a str, updated_ms: i64) -> Candidate<'a> {
        Candidate {
            alias: id,
            run: id,
            cwd,
            updated_ms,
            interactive: true,
        }
    }

    #[test]
    fn the_presence_lock_names_the_run_even_without_a_tty() {
        let cands = vec![cand(TOP, "/w/a", 1), cand(RUNNING, "/w/a", 99)];
        let procs = table(vec![
            proc(10, Some("/dev/ttys001"), "/bin/agy"),
            proc(11, None, "/bin/agy -p do it"),
            proc(12, Some("/dev/ttys002"), "/bin/zsh"),
        ]);
        let lock = |id: &str| format!("/h/presence/{id}.lock");
        let live = attribute(
            &cands,
            &procs,
            |pids| {
                assert_eq!(pids, &[10, 11]);
                HashMap::from([
                    (10, vec!["/h/cache/x".into(), lock(TOP)]),
                    (11, vec![lock(RUNNING)]),
                ])
            },
            |_| panic!("every process holds a lock"),
        );
        assert_eq!(live.get(TOP), Some(&10));
        assert_eq!(live.get(RUNNING), Some(&11));
        assert_eq!(live.len(), 2);
    }

    #[test]
    fn a_sub_agent_lock_belongs_to_its_top_level_run() {
        let cands = vec![
            cand(TOP, "/w/a", 1),
            Candidate {
                alias: CHILD,
                run: TOP,
                cwd: "/w/a",
                updated_ms: 1,
                interactive: true,
            },
        ];
        let procs = table(vec![proc(10, Some("/dev/ttys001"), "agy")]);
        let live = attribute(
            &cands,
            &procs,
            |_| HashMap::from([(10, vec![format!("/h/presence/{CHILD}.lock")])]),
            |_| HashMap::new(),
        );
        assert_eq!(live.get(TOP), Some(&10));
    }

    #[test]
    fn a_lock_outside_presence_or_for_an_unknown_id_is_ignored() {
        let cands = vec![cand(TOP, "/w/a", 1)];
        let procs = table(vec![proc(10, Some("/dev/ttys001"), "agy")]);
        let live = attribute(
            &cands,
            &procs,
            |_| {
                HashMap::from([(
                    10,
                    vec![
                        format!("/h/other/{TOP}.lock"),
                        format!("/h/presence/{RUNNING}.lock"),
                    ],
                )])
            },
            |_| HashMap::new(),
        );
        assert!(live.is_empty());
    }

    #[test]
    fn without_a_lock_argv_then_cwd_attribute_the_process() {
        let cands = vec![
            cand(TOP, "/w/a", 1),
            cand(RUNNING, "/w/b", 5),
            cand(KILLED, "/w/b", 9),
            cand(UNSET, "/w/c", 2),
        ];
        let procs = table(vec![
            proc(
                10,
                Some("/dev/ttys001"),
                &format!("agy --conversation {TOP}"),
            ),
            proc(20, Some("/dev/ttys002"), "agy"),
            proc(30, Some("/dev/ttys003"), &format!("agy -r {UNSET}")),
        ]);
        let live = attribute(
            &cands,
            &procs,
            |_| HashMap::new(),
            |pids| {
                assert_eq!(pids, &[20]);
                HashMap::from([(20, "/w/b".to_string())])
            },
        );
        assert_eq!(live.get(TOP), Some(&10));
        assert_eq!(live.get(UNSET), Some(&30));
        assert_eq!(live.get(KILLED), Some(&20), "newest run in the cwd");
        assert_eq!(live.get(RUNNING), None);
    }

    #[test]
    fn a_lock_holder_is_not_matched_again_by_cwd() {
        let cands = vec![cand(TOP, "/w/a", 1), cand(RUNNING, "/w/a", 9)];
        let procs = table(vec![proc(10, Some("/dev/ttys001"), "agy")]);
        let live = attribute(
            &cands,
            &procs,
            |_| HashMap::from([(10, vec![format!("/h/presence/{TOP}.lock")])]),
            |_| panic!("the holder is already attributed"),
        );
        assert_eq!(live.len(), 1);
        assert_eq!(live.get(TOP), Some(&10));
    }

    fn no_files(_: &[u32]) -> HashMap<u32, Vec<String>> {
        HashMap::new()
    }

    fn lock_files(_: &[u32]) -> HashMap<u32, Vec<String>> {
        HashMap::from([
            (10, vec![format!("/h/presence/{TOP}.lock")]),
            (11, vec![format!("/h/presence/{RUNNING}.lock")]),
        ])
    }

    fn no_cwds(_: &[u32]) -> HashMap<u32, String> {
        HashMap::new()
    }

    #[test]
    fn adapter_builds_records() {
        let tmp = tempfile::tempdir().unwrap();
        make_home(tmp.path());
        let procs = table(vec![
            proc(10, Some("/dev/ttys001"), "agy"),
            proc(11, None, "agy -p go"),
        ]);
        let ctx = ScanCtx {
            procs: &procs,
            now: chrono::Utc::now(),
        };
        let mut a = AntigravityAdapter::new(tmp.path().to_path_buf(), "/home".into())
            .with_probes(lock_files, no_cwds);
        let recs = a.scan(&ctx);
        assert_eq!(recs.len(), 4);
        let by = |id: &str| recs.iter().find(|r| r.native_id == id).unwrap();

        let top = by(TOP);
        assert_eq!(top.harness, Harness::Antigravity);
        assert_eq!(top.title, "Fix login");
        assert_eq!(top.name.as_deref(), Some("Fix login"));
        assert_eq!(top.cwd, "/w/my api");
        assert_eq!(top.last_prompt.as_deref(), Some("add a test"));
        assert_eq!(top.started.timestamp_millis(), 1796900000000);
        // The sub-agent's newer update time and running status fold in.
        assert_eq!(top.updated.to_rfc3339(), "2026-12-10T18:30:00+00:00");
        let live = top.live.as_ref().unwrap();
        assert_eq!((live.pid, live.status), (10, LiveStatus::Busy));
        assert_eq!(live.tty.as_deref(), Some("/dev/ttys001"));
        assert!(!top.headless);

        let running = by(RUNNING);
        assert_eq!(running.title, "Refactor the parser");
        assert_eq!(running.name, None);
        assert!(running.headless, "print mode has no terminal");
        assert_eq!(running.live.as_ref().unwrap().tty, None);

        let killed = by(KILLED);
        assert!(killed.live.is_none());
        let unset = by(UNSET);
        assert_eq!(unset.title, "(untitled)");
        assert_eq!(unset.cwd, "/home");
        assert_eq!(unset.updated, DateTime::<Utc>::default());
    }

    #[test]
    fn an_idle_conversation_with_a_process_reads_idle() {
        let tmp = tempfile::tempdir().unwrap();
        make_home(tmp.path());
        let procs = table(vec![proc(10, Some("/dev/ttys001"), "agy")]);
        let ctx = ScanCtx {
            procs: &procs,
            now: chrono::Utc::now(),
        };
        fn killed_lock(_: &[u32]) -> HashMap<u32, Vec<String>> {
            HashMap::from([(10, vec![format!("/h/presence/{KILLED}.lock")])])
        }
        let mut a = AntigravityAdapter::new(tmp.path().to_path_buf(), "/home".into())
            .with_probes(killed_lock, no_cwds);
        let recs = a.scan(&ctx);
        let r = recs.iter().find(|r| r.native_id == KILLED).unwrap();
        assert_eq!(r.live.as_ref().unwrap().status, LiveStatus::Idle);
    }

    #[test]
    fn a_missing_store_lists_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let procs = HashMap::new();
        let ctx = ScanCtx {
            procs: &procs,
            now: chrono::Utc::now(),
        };
        let mut a = AntigravityAdapter::new(tmp.path().to_path_buf(), "/home".into())
            .with_probes(no_files, no_cwds);
        assert!(a.scan(&ctx).is_empty());
    }
}
