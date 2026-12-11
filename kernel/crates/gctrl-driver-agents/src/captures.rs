//! Captures: images a run produced while it worked (spec § Captures).
//!
//! Three kinds exist. A transcript capture is an `image` block in a Claude
//! Code `tool_result`. A file capture is an image file a Claude Code tool
//! call named and wrote while the call ran. A Codex capture is an
//! `input_image` item in a tool output of a rollout. The scans keep
//! positions, not pixels; the readers here fetch the bytes on demand.

use crate::text::clip;
use base64::Engine;
use chrono::{DateTime, Utc};
use memchr::{memchr, memmem};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The graph lists at most this many captures: the newest.
pub const MAX_CAPTURES: usize = 300;
/// Longest label, in characters.
pub const NAME_MAX: usize = 120;
/// Largest image file a file capture serves.
pub const MAX_FILE: u64 = 20 * 1024 * 1024;
/// Most paths one call or result contributes.
const MAX_PATHS: usize = 32;

/// A transcript line is parsed for image blocks and labelled calls when it
/// holds one of these.
const MARKERS: [&[u8]; 3] = [
    b"\"type\":\"image\"",
    b"\"name\":\"Read\"",
    b"\"name\":\"mcp__",
];

/// A line that names an image file holds one of these.
const EXT_MARKERS: [&[u8]; 10] = [
    b".png", b".PNG", b".jpg", b".JPG", b".jpeg", b".JPEG", b".gif", b".GIF", b".webp", b".WEBP",
];

const IMAGE_EXTS: [&str; 5] = [".png", ".jpg", ".jpeg", ".gif", ".webp"];

fn names_image_file(raw: &[u8]) -> bool {
    EXT_MARKERS.iter().any(|m| memmem::find(raw, m).is_some())
}

/// An image position in a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// `main`, or the sub-agent's agentId.
    pub file: String,
    /// Byte offset of the line in that file.
    pub offset: u64,
    /// The image's position among the line's images, from 0.
    pub n: u32,
    pub label: String,
    pub media_type: String,
    pub at: Option<String>,
    /// The step text that was current when the result was recorded.
    pub step: Option<String>,
}

impl Found {
    pub fn id(&self) -> String {
        format!("t.{}.{}.{}", self.file, self.offset, self.n)
    }
}

/// An image path a finished call named, with the call's time window.
#[derive(Debug, Clone, PartialEq)]
pub struct FileCand {
    /// `main`, or the sub-agent's agentId.
    pub file: String,
    /// Byte offset of the line that finished the call.
    pub offset: u64,
    /// The path's position among the finishing line's paths, from 0.
    pub n: u32,
    /// The path as the call wrote it: absolute, `~/`, or relative to the cwd.
    pub path: String,
    /// The call's window in milliseconds since the epoch: the `tool_use`
    /// line, and the `tool_result` line or task notification.
    pub start: i64,
    pub end: i64,
    pub at: Option<String>,
    pub step: Option<String>,
}

impl FileCand {
    pub fn id(&self) -> String {
        format!("f.{}.{}.{}", self.file, self.offset, self.n)
    }
}

/// What a transcript says about its images, folded line by line.
#[derive(Debug, Default)]
pub struct CaptureScan {
    /// Byte offset the last parse reached (sub-agent files; the main
    /// transcript's offset lives with its task state).
    pub offset: u64,
    /// `tool_use_id` → (label, is a PDF read) for `Read` and MCP calls.
    tools: HashMap<String, (String, bool)>,
    pub found: Vec<Found>,
    /// `tool_use_id` → the time its `tool_use` line was recorded.
    starts: HashMap<String, i64>,
    /// Calls with `run_in_background`: they finish at their notification.
    background: HashSet<String>,
    /// `tool_use_id` → image paths its input names.
    pending: HashMap<String, Vec<String>>,
    pub files: Vec<FileCand>,
}

/// The `tool_result` images of a `user` line, in order, with the call each
/// answers. The same image repeated in `toolUseResult` is not counted.
fn images(line: &Value) -> Vec<(&str, &Value)> {
    let mut out = Vec::new();
    for block in crate::network::content(line) {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let id = block
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(items) = block.get("content").and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            if item.get("type").and_then(Value::as_str) == Some("image") {
                out.push((id, item));
            }
        }
    }
    out
}

fn media_type(image: &Value) -> Option<&str> {
    image
        .get("source")?
        .get("media_type")?
        .as_str()
        .filter(|m| m.starts_with("image/"))
}

/// Milliseconds since the epoch of an RFC 3339 time.
fn millis(ts: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|t| t.with_timezone(&Utc).timestamp_millis())
}

/// The value of the last `"timestamp":"…"` of a line, in milliseconds.
fn last_timestamp(raw: &[u8]) -> Option<i64> {
    let key = b"\"timestamp\":\"";
    let at = memmem::rfind(raw, key)? + key.len();
    let end = at + memchr(b'"', &raw[at..])?;
    millis(std::str::from_utf8(&raw[at..end]).ok()?)
}

/// The string values that follow each occurrence of `key` in `raw`.
fn values_after<'a>(raw: &'a [u8], key: &'a [u8]) -> impl Iterator<Item = &'a str> + 'a {
    memmem::find_iter(raw, key).filter_map(move |i| {
        let at = i + key.len();
        let end = at + memchr(b'"', &raw[at..])?;
        std::str::from_utf8(&raw[at..end]).ok()
    })
}

/// The ids of the `tool_use` blocks of a line: the `"id"` nearest each
/// `"type":"tool_use"`, after it in Claude Code's key order.
fn tool_use_ids(raw: &[u8]) -> Vec<&str> {
    const KEY: &[u8] = b"\"id\":\"";
    const REACH: usize = 120;
    let value = |from: usize| -> Option<&str> {
        let at = from + KEY.len();
        let end = at + memchr(b'"', &raw[at..])?;
        std::str::from_utf8(&raw[at..end]).ok()
    };
    memmem::find_iter(raw, b"\"type\":\"tool_use\"")
        .filter_map(|i| {
            let after = &raw[i..raw.len().min(i + REACH)];
            if let Some(k) = memmem::find(after, KEY) {
                return value(i + k);
            }
            let from = i.saturating_sub(REACH);
            memmem::rfind(&raw[from..i], KEY).and_then(|k| value(from + k))
        })
        .collect()
}

fn is_path_break(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\''
                | '`'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | ','
                | ';'
                | '='
                | '|'
                | ':'
        )
}

/// Image paths written in `text`: runs that end in an image extension.
pub fn paths_in_text(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for ext in IMAGE_EXTS {
        for (i, _) in lower.match_indices(ext) {
            let end = i + ext.len();
            // `.jpg` of `.jpgx` is not an extension.
            if lower[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            let start = text[..i]
                .char_indices()
                .rev()
                .find(|(_, c)| is_path_break(*c))
                .map_or(0, |(p, c)| p + c.len_utf8());
            spans.push((start, end));
        }
    }
    spans.sort_unstable();
    let mut out: Vec<String> = Vec::new();
    for (s, e) in spans {
        let p = &text[s..e];
        if p.len() > ext_len(p) && !p.starts_with("//") && !out.iter().any(|o| o == p) {
            out.push(p.to_string());
        }
        if out.len() >= MAX_PATHS {
            break;
        }
    }
    out
}

fn ext_len(p: &str) -> usize {
    IMAGE_EXTS
        .iter()
        .find(|e| p.to_ascii_lowercase().ends_with(*e))
        .map_or(0, |e| e.len())
}

/// Image paths in the string values of a tool call's input. A value that
/// is only a path may hold spaces.
fn paths_in_input(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if !t.is_empty()
                && !t.contains('\n')
                && !t.contains("://")
                && (t.starts_with(['/', '~', '.']) || !t.contains(char::is_whitespace))
                && ext_len(t) > 0
                && t.len() > ext_len(t)
                && !out.iter().any(|o| o == t)
            {
                out.push(t.to_string());
            }
            for p in paths_in_text(s) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| paths_in_input(x, out)),
        Value::Object(o) => o.values().for_each(|x| paths_in_input(x, out)),
        _ => {}
    }
    out.truncate(MAX_PATHS);
}

/// The text of a `tool_result` block's content.
fn result_text(block: &Value) -> String {
    match block.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

impl CaptureScan {
    /// Note what the line says about call timing and decide whether it
    /// needs a parse: it holds an image, a labelled call, an image path,
    /// a task notification, or the result of a call that named a path.
    pub fn wants(&mut self, raw: &[u8]) -> bool {
        let is_use = memmem::find(raw, b"\"type\":\"tool_use\"").is_some();
        if is_use {
            if let Some(ts) = last_timestamp(raw) {
                for id in tool_use_ids(raw) {
                    self.starts.insert(id.to_string(), ts);
                }
            }
            // The parse tells which of the line's calls run in the background.
            if memmem::find(raw, b"\"run_in_background\":true").is_some() {
                return true;
            }
        }
        if MARKERS.iter().any(|m| memmem::find(raw, m).is_some()) || names_image_file(raw) {
            return true;
        }
        if memmem::find(raw, b"<task-notification>").is_some() {
            return true;
        }
        memmem::find(raw, b"\"type\":\"tool_result\"").is_some()
            && values_after(raw, b"\"tool_use_id\":\"").any(|id| self.pending.contains_key(id))
    }

    /// Parse `raw` when it may hold a call or an image.
    pub fn ingest_bytes(&mut self, file: &str, offset: u64, raw: &[u8], step: Option<&str>) {
        if !self.wants(raw) {
            return;
        }
        if let Ok(line) = serde_json::from_slice::<Value>(raw) {
            self.ingest(file, offset, &line, step);
        }
    }

    /// Fold one parsed record. `step` is the step current at this record.
    pub fn ingest(&mut self, file: &str, offset: u64, line: &Value, step: Option<&str>) {
        let ts = line.get("timestamp").and_then(Value::as_str);
        match line.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                for block in crate::network::content(line) {
                    self.note_call(block);
                    self.note_input(block, ts.and_then(millis));
                }
            }
            Some("user") => {
                let at = ts.filter(|t| !t.is_empty());
                for (n, (tool_id, image)) in images(line).into_iter().enumerate() {
                    let (label, pdf) = self
                        .tools
                        .get(tool_id)
                        .cloned()
                        .unwrap_or_else(|| ("image".into(), false));
                    let Some(media) = media_type(image) else {
                        continue;
                    };
                    if pdf {
                        continue;
                    }
                    self.found.push(Found {
                        file: file.to_string(),
                        offset,
                        n: n as u32,
                        label,
                        media_type: media.to_string(),
                        at: at.map(str::to_string),
                        step: step.map(str::to_string),
                    });
                }
                self.finish_results(file, offset, line, step);
            }
            Some("attachment") => self.finish_notification(file, offset, line, step),
            _ => {}
        }
    }

    /// Remember when a call started, whether it runs in the background,
    /// and the image paths its input names.
    fn note_input(&mut self, block: &Value, at: Option<i64>) {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            return;
        }
        let Some(id) = block.get("id").and_then(Value::as_str) else {
            return;
        };
        if let Some(at) = at {
            self.starts.insert(id.to_string(), at);
        }
        let input = block.get("input").unwrap_or(&Value::Null);
        if input.get("run_in_background").and_then(Value::as_bool) == Some(true) {
            self.background.insert(id.to_string());
        }
        let mut paths = Vec::new();
        paths_in_input(input, &mut paths);
        if !paths.is_empty() {
            self.pending.insert(id.to_string(), paths);
        }
    }

    /// Turn the paths a finished call named into candidates.
    fn finish(
        &mut self,
        (file, offset, step): (&str, u64, Option<&str>),
        id: &str,
        end: Option<(i64, &str)>,
        extra: Vec<String>,
        has_image: bool,
        n: &mut u32,
    ) {
        let start = self.starts.remove(id);
        let named = self.pending.remove(id).unwrap_or_default();
        let (Some(start), Some((end, at))) = (start, end) else {
            return;
        };
        // An image block in the result is the capture of what the call read.
        let mut paths = if has_image { Vec::new() } else { named };
        for p in extra {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
        paths.truncate(MAX_PATHS);
        for path in paths {
            self.files.push(FileCand {
                file: file.to_string(),
                offset,
                n: *n,
                path,
                start,
                end,
                at: Some(at.to_string()),
                step: step.map(str::to_string),
            });
            *n += 1;
        }
    }

    fn finish_results(&mut self, file: &str, offset: u64, line: &Value, step: Option<&str>) {
        let ts = line.get("timestamp").and_then(Value::as_str);
        let end = ts.and_then(|t| millis(t).map(|m| (m, t)));
        let mut n = 0;
        for block in crate::network::content(line) {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            if self.background.contains(id) {
                continue;
            }
            let has_image = block
                .get("content")
                .and_then(Value::as_array)
                .is_some_and(|a| {
                    a.iter()
                        .any(|i| i.get("type").and_then(Value::as_str) == Some("image"))
                });
            let extra = paths_in_text(&result_text(block));
            self.finish((file, offset, step), id, end, extra, has_image, &mut n);
        }
    }

    fn finish_notification(&mut self, file: &str, offset: u64, line: &Value, step: Option<&str>) {
        let att = line.get("attachment").unwrap_or(&Value::Null);
        if att.get("type").and_then(Value::as_str) != Some("queued_command") {
            return;
        }
        let Some(text) = att.get("prompt").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = text
            .split_once("<tool-use-id>")
            .and_then(|(_, r)| r.split_once("</tool-use-id>"))
            .map(|(id, _)| id.trim())
        else {
            return;
        };
        if !self.background.remove(id) {
            return;
        }
        let ts = line.get("timestamp").and_then(Value::as_str);
        let end = ts.and_then(|t| millis(t).map(|m| (m, t)));
        let mut n = 0;
        self.finish(
            (file, offset, step),
            id,
            end,
            paths_in_text(text),
            false,
            &mut n,
        );
    }

    /// Remember a `Read` or MCP call's label until its result arrives.
    fn note_call(&mut self, block: &Value) {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            return;
        }
        let (Some(name), Some(id)) = (
            block.get("name").and_then(Value::as_str),
            block.get("id").and_then(Value::as_str),
        ) else {
            return;
        };
        let input = block.get("input").unwrap_or(&Value::Null);
        let entry = if name == "Read" {
            let path = input
                .get("file_path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let file = Path::new(path)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or("image");
            let pdf = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
            (clip(file, NAME_MAX), pdf)
        } else if name.starts_with("mcp__") {
            let tool = name.splitn(3, "__").nth(2).unwrap_or(name);
            let label = match input.get("action").and_then(Value::as_str) {
                Some(a) if !a.is_empty() => format!("{tool} {a}"),
                _ => tool.to_string(),
            };
            (clip(&label, NAME_MAX), false)
        } else {
            return;
        };
        self.tools.insert(id.to_string(), entry);
    }
}

/// The media type and bytes of image `n` of the line at `offset` in `path`.
pub fn read_image(path: &Path, offset: u64, n: u32) -> Option<(String, Vec<u8>)> {
    let mut reader = BufReader::new(std::fs::File::open(path).ok()?);
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::new();
    reader.read_until(b'\n', &mut buf).ok()?;
    let line: Value = serde_json::from_slice(&buf).ok()?;
    let (_, image) = images(&line).into_iter().nth(n as usize)?;
    let media = media_type(image)?.to_string();
    let data = image.get("source")?.get("data")?.as_str()?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    Some((media, bytes))
}

/// The media type a file's first bytes show: PNG, JPEG, GIF or WebP.
pub fn sniff(body: &[u8]) -> Option<&'static str> {
    if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if body.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if body.starts_with(b"GIF87a") || body.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if body.len() >= 12 && &body[..4] == b"RIFF" && &body[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// Where a run's file captures may live.
pub struct Roots {
    home: PathBuf,
    cwd: PathBuf,
    /// Canonical directories: the cwd, the session's temp directory and
    /// `~/Downloads`.
    allowed: Vec<PathBuf>,
}

impl Roots {
    /// The roots of the Claude Code session `session` that ran in `cwd`.
    pub fn new(home: &Path, cwd: &str, session: &str) -> Self {
        let mut allowed = Vec::new();
        let mut add = |p: PathBuf| {
            if let Ok(c) = p.canonicalize() {
                if !allowed.contains(&c) {
                    allowed.push(c);
                }
            }
        };
        if !cwd.is_empty() {
            add(PathBuf::from(cwd));
        }
        add(home.join("Downloads"));
        if crate::tasks::valid_agent_id(session) {
            let mut temps = vec![PathBuf::from("/tmp"), std::env::temp_dir()];
            temps.dedup();
            for tmp in temps {
                let Ok(top) = std::fs::read_dir(tmp) else {
                    continue;
                };
                for user in top.flatten() {
                    if !user.file_name().to_string_lossy().starts_with("claude-") {
                        continue;
                    }
                    let Ok(slugs) = std::fs::read_dir(user.path()) else {
                        continue;
                    };
                    for slug in slugs.flatten() {
                        add(slug.path().join(session));
                    }
                }
            }
        }
        Self {
            home: home.to_path_buf(),
            cwd: PathBuf::from(cwd),
            allowed,
        }
    }

    fn resolve(&self, path: &str) -> PathBuf {
        if let Some(rest) = path.strip_prefix("~/") {
            self.home.join(rest)
        } else {
            self.cwd.join(path)
        }
    }

    /// The canonical path and media type of the image `cand` names, when
    /// the file passes rules 2 to 4 of the spec's § Captures.
    pub fn verify(&self, cand: &FileCand) -> Option<(PathBuf, &'static str)> {
        let path = self.resolve(&cand.path);
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return None;
        }
        let modified = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as i64;
        if modified < cand.start || modified > cand.end {
            return None;
        }
        let canon = path.canonicalize().ok()?;
        if !self.allowed.iter().any(|root| canon.starts_with(root)) {
            return None;
        }
        let mut head = [0u8; 12];
        let n = std::fs::File::open(&canon).ok()?.read(&mut head).ok()?;
        Some((canon, sniff(&head[..n])?))
    }
}

/// The bytes of a file capture's image, read again and checked again.
pub fn read_file(path: &Path) -> Option<(String, Vec<u8>)> {
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let media = sniff(&bytes)?;
    Some((media.to_string(), bytes))
}

/// The step in progress in a session-map step list, else the next one due.
pub fn current_step(steps: &[Value]) -> Option<String> {
    let status = |s: &Value| s.get("status").and_then(Value::as_str).map(str::to_owned);
    let text = |s: &Value| s.get("text").and_then(Value::as_str).map(|t| clip(t, 200));
    steps
        .iter()
        .find(|s| status(s).as_deref() == Some("in_progress"))
        .or_else(|| {
            steps
                .iter()
                .find(|s| status(s).as_deref() == Some("pending"))
        })
        .and_then(text)
}

/// An image in a Codex tool output.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexFound {
    /// Byte offset of the line in the rollout.
    pub offset: u64,
    /// The image's position among the line's output images, from 0.
    pub n: u32,
    pub label: String,
    pub media_type: String,
    pub at: Option<String>,
    pub step: Option<String>,
}

impl CodexFound {
    pub fn id(&self) -> String {
        format!("c.{}.{}", self.offset, self.n)
    }
}

/// What a Codex rollout says about its tool-output images.
#[derive(Debug, Default)]
pub struct CodexScan {
    pub offset: u64,
    /// `call_id` → the tool's name.
    calls: HashMap<String, String>,
    step: Option<String>,
    pub found: Vec<CodexFound>,
}

/// The output images of a rollout line: `(media type, data URL payload)`.
fn codex_images(line: &Value) -> Vec<(&str, &str)> {
    let payload = line.get("payload").unwrap_or(&Value::Null);
    if line.get("type").and_then(Value::as_str) != Some("response_item")
        || !matches!(
            payload.get("type").and_then(Value::as_str),
            Some("custom_tool_call_output" | "function_call_output")
        )
    {
        return Vec::new();
    }
    let Some(items) = payload.get("output").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("input_image"))
        .filter_map(|i| {
            let url = i.get("image_url")?;
            let url = url.as_str().or_else(|| url.get("url")?.as_str())?;
            let rest = url.strip_prefix("data:")?;
            let (head, data) = rest.split_once(',')?;
            let media = head.strip_suffix(";base64")?;
            media.starts_with("image/").then_some((media, data))
        })
        .collect()
}

impl CodexScan {
    /// Fold one rollout line. Lines that are neither a call nor an output
    /// image skip parsing.
    pub fn ingest_bytes(&mut self, offset: u64, raw: &[u8], fallback_step: Option<&str>) {
        let is_call = memmem::find(raw, b"\"type\":\"custom_tool_call\"").is_some()
            || memmem::find(raw, b"\"type\":\"function_call\"").is_some();
        if is_call {
            let id = values_after(raw, b"\"call_id\":\"").next();
            let name = values_after(raw, b"\"name\":\"").next();
            if let (Some(id), Some(name)) = (id, name) {
                self.calls.insert(id.to_string(), name.to_string());
                if name.ends_with("session-map__update") || name.ends_with("session_map__update") {
                    self.map_update(raw);
                }
            }
            return;
        }
        if memmem::find(raw, b"\"input_image\"").is_none()
            || memmem::find(raw, b"_call_output\"").is_none()
        {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        let call = line
            .get("payload")
            .and_then(|p| p.get("call_id"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let label = clip(
            self.calls.get(call).map_or("image", String::as_str),
            NAME_MAX,
        );
        let at = line
            .get("timestamp")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        for (n, (media, _)) in codex_images(&line).into_iter().enumerate() {
            self.found.push(CodexFound {
                offset,
                n: n as u32,
                label: label.clone(),
                media_type: media.to_string(),
                at: at.clone(),
                step: self
                    .step
                    .clone()
                    .or_else(|| fallback_step.map(str::to_string)),
            });
        }
    }

    fn map_update(&mut self, raw: &[u8]) {
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            return;
        };
        let payload = line.get("payload").unwrap_or(&Value::Null);
        let args = ["arguments", "input"]
            .iter()
            .filter_map(|k| payload.get(*k))
            .find_map(|v| match v {
                Value::String(s) => serde_json::from_str::<Value>(s).ok(),
                other => Some(other.clone()),
            });
        if let Some(steps) = args
            .as_ref()
            .and_then(|a| a.get("steps"))
            .and_then(Value::as_array)
        {
            self.step = current_step(steps);
        }
    }
}

/// The media type and bytes of image `n` of the rollout line at `offset`.
pub fn read_codex_image(path: &Path, offset: u64, n: u32) -> Option<(String, Vec<u8>)> {
    let mut reader = BufReader::new(std::fs::File::open(path).ok()?);
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::new();
    reader.read_until(b'\n', &mut buf).ok()?;
    let line: Value = serde_json::from_slice(&buf).ok()?;
    let (_, data) = codex_images(&line).into_iter().nth(n as usize)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    let media = sniff(&bytes)?;
    Some((media.to_string(), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";
    const SID: &str = "cafe0000-0000-4000-8000-0000000000aa";

    #[test]
    fn sniffs_the_four_image_types() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"<svg>"), None);
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn counts_each_result_image_once_and_skips_pdf_reads() {
        let mut scan = CaptureScan::default();
        let call = |name: &str, id: &str, input: Value| {
            serde_json::json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","name":name,"id":id,"input":input}]}})
        };
        scan.ingest(
            "main",
            0,
            &call(
                "Read",
                "r1",
                serde_json::json!({"file_path": "/x/board.png"}),
            ),
            None,
        );
        scan.ingest(
            "main",
            1,
            &call("Read", "r2", serde_json::json!({"file_path": "/x/doc.PDF"})),
            None,
        );
        scan.ingest(
            "main",
            2,
            &call(
                "mcp__claude-in-chrome__computer",
                "c1",
                serde_json::json!({"action": "screenshot"}),
            ),
            None,
        );
        scan.ingest(
            "main",
            3,
            &call(
                "mcp__claude-in-chrome__browser_batch",
                "c2",
                serde_json::json!({}),
            ),
            None,
        );
        let img = |t: &str| serde_json::json!({"type":"image","source":{"type":"base64","media_type":t,"data":"AAAA"}});
        let result = |blocks: Vec<Value>| {
            serde_json::json!({"type":"user","timestamp":"2026-12-10T08:00:00.000Z",
                "message":{"content": blocks},
                "toolUseResult":{"content":[img("image/png")]}})
        };
        let tr = |id: &str, items: Vec<Value>| serde_json::json!({"type":"tool_result","tool_use_id":id,"content":items});
        scan.ingest(
            "main",
            10,
            &result(vec![tr("r1", vec![img("image/png")])]),
            Some("S"),
        );
        scan.ingest(
            "main",
            11,
            &result(vec![tr("r2", vec![img("image/jpeg"), img("image/jpeg")])]),
            None,
        );
        scan.ingest(
            "main",
            12,
            &result(vec![
                tr(
                    "c1",
                    vec![
                        serde_json::json!({"type":"text","text":"shot"}),
                        img("image/jpeg"),
                    ],
                ),
                tr("c2", vec![img("image/png"), img("image/png")]),
            ]),
            None,
        );
        let ids: Vec<(String, &str, &str)> = scan
            .found
            .iter()
            .map(|f| (f.id(), f.label.as_str(), f.media_type.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("t.main.10.0".to_string(), "board.png", "image/png"),
                (
                    "t.main.12.0".to_string(),
                    "computer screenshot",
                    "image/jpeg"
                ),
                ("t.main.12.1".to_string(), "browser_batch", "image/png"),
                ("t.main.12.2".to_string(), "browser_batch", "image/png"),
            ]
        );
        assert_eq!(scan.found[0].step.as_deref(), Some("S"));
        assert_eq!(
            scan.found[0].at.as_deref(),
            Some("2026-12-10T08:00:00.000Z")
        );
    }

    #[test]
    fn reads_an_image_back_from_its_line() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("t.jsonl");
        let data = base64::engine::general_purpose::STANDARD.encode(PNG);
        let line = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","content":[
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}},
            {"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}]}]}})
        .to_string();
        std::fs::write(&path, format!("skip\n{line}\n")).unwrap();
        let (media, bytes) = read_image(&path, 5, 1).unwrap();
        assert_eq!((media.as_str(), bytes.as_slice()), ("image/png", PNG));
        assert!(read_image(&path, 5, 2).is_none());
        assert!(read_image(&path, 0, 0).is_none());
    }

    fn t(sec: u32) -> String {
        format!("2026-12-10T08:00:{sec:02}.000Z")
    }

    fn ms(sec: u32) -> i64 {
        millis(&t(sec)).unwrap()
    }

    fn use_line(at: &str, id: &str, name: &str, input: Value) -> String {
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}]}},"timestamp":"{at}"}}"#
        )
    }

    fn res_line(at: &str, id: &str, text: &str) -> String {
        let text = serde_json::to_string(text).unwrap();
        format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","content":{text}}}]}},"timestamp":"{at}"}}"#
        )
    }

    fn note_line(at: &str, id: &str, extra: &str) -> String {
        let prompt = format!(
            "<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>{id}</tool-use-id>\n<status>completed</status>{extra}</task-notification>"
        );
        serde_json::json!({"type":"attachment","timestamp":at,
            "attachment":{"type":"queued_command","prompt":prompt,"timestamp":at}})
        .to_string()
    }

    fn feed(lines: &[String]) -> CaptureScan {
        let mut scan = CaptureScan::default();
        let mut offset = 0;
        for l in lines {
            scan.ingest_bytes("main", offset, l.as_bytes(), Some("S"));
            offset += l.len() as u64 + 1;
        }
        scan
    }

    fn paths(scan: &CaptureScan) -> Vec<(&str, i64, i64)> {
        scan.files
            .iter()
            .map(|f| (f.path.as_str(), f.start, f.end))
            .collect()
    }

    #[test]
    fn finds_image_paths_in_text_and_input() {
        assert_eq!(
            paths_in_text("saved /tmp/a/b.PNG, ![x](out/c.jpeg) https://x.io/y.png d.jpgx e.webp"),
            vec!["/tmp/a/b.PNG", "out/c.jpeg", "e.webp"]
        );
        let mut out = Vec::new();
        paths_in_input(
            &serde_json::json!({"file_path": "/w/My Shot.png", "cmd": "cp /w/a.gif ~/b.gif"}),
            &mut out,
        );
        out.sort();
        assert_eq!(
            out,
            vec!["/w/My Shot.png", "/w/a.gif", "Shot.png", "~/b.gif"]
        );
    }

    #[test]
    fn a_result_naming_a_file_is_a_candidate_with_the_call_window() {
        let scan = feed(&[
            use_line(
                &t(1),
                "u1",
                "Write",
                serde_json::json!({"file_path": "/w/shot.png"}),
            ),
            res_line(&t(5), "u1", "File created at /w/shot.png"),
        ]);
        assert_eq!(paths(&scan), vec![("/w/shot.png", ms(1), ms(5))]);
        assert_eq!(
            scan.files[0].id(),
            format!("f.main.{}.0", scan.files[0].offset)
        );
        assert_eq!(scan.files[0].step.as_deref(), Some("S"));
    }

    #[test]
    fn a_call_finishing_with_no_path_in_its_result_still_ends_its_window() {
        let scan = feed(&[
            use_line(
                &t(1),
                "u1",
                "Bash",
                serde_json::json!({"command": "plot --out out/p.png"}),
            ),
            res_line(&t(7), "u1", "done"),
            use_line(&t(8), "u2", "Bash", serde_json::json!({"command": "ls"})),
            res_line(&t(9), "u2", "nothing"),
        ]);
        assert_eq!(paths(&scan), vec![("out/p.png", ms(1), ms(7))]);
    }

    #[test]
    fn a_result_naming_a_path_the_input_did_not_uses_the_tool_use_time() {
        let scan = feed(&[
            use_line(&t(2), "u1", "Bash", serde_json::json!({"command": "make"})),
            res_line(&t(6), "u1", "wrote build/o.png"),
        ]);
        assert_eq!(paths(&scan), vec![("build/o.png", ms(2), ms(6))]);
    }

    #[test]
    fn an_image_block_in_the_result_drops_the_input_path() {
        let img =
            r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}"#;
        let line = format!(
            r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"r1","content":[{img}]}}]}},"timestamp":"{}"}}"#,
            t(3)
        );
        let scan = feed(&[
            use_line(
                &t(1),
                "r1",
                "Read",
                serde_json::json!({"file_path": "/w/board.png"}),
            ),
            line,
        ]);
        assert!(scan.files.is_empty());
        assert_eq!(scan.found.len(), 1);
    }

    #[test]
    fn a_background_call_ends_at_its_notification() {
        let scan = feed(&[
            use_line(
                &t(1),
                "b1",
                "Bash",
                serde_json::json!({"command": "long --out /w/bg.png", "run_in_background": true}),
            ),
            res_line(
                &t(2),
                "b1",
                "Command running in background with ID: b1 out /w/early.png",
            ),
            note_line(&t(20), "b1", "<summary>wrote /w/late.png</summary>"),
        ]);
        assert_eq!(
            paths(&scan),
            vec![("/w/bg.png", ms(1), ms(20)), ("/w/late.png", ms(1), ms(20))]
        );
    }

    #[test]
    fn a_notification_for_a_foreground_or_unknown_call_adds_nothing() {
        let scan = feed(&[
            use_line(&t(1), "f1", "Bash", serde_json::json!({"command": "x"})),
            note_line(&t(2), "f1", "<summary>/w/a.png</summary>"),
            note_line(&t(3), "nope", "<summary>/w/b.png</summary>"),
        ]);
        assert!(scan.files.is_empty());
    }

    #[test]
    fn lines_naming_no_image_path_skip_parsing() {
        let mut scan = CaptureScan::default();
        assert!(!scan
            .wants(use_line(&t(1), "u1", "Bash", serde_json::json!({"command": "ls"})).as_bytes()));
        assert!(!scan.wants(res_line(&t(2), "u1", "ok").as_bytes()));
        assert!(scan.wants(res_line(&t(2), "u1", "a.png").as_bytes()));
    }

    fn set_mtime(path: &Path, at: SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    fn at_ms(m: i64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(m as u64)
    }

    fn cand(path: &str, start: i64, end: i64) -> FileCand {
        FileCand {
            file: "main".into(),
            offset: 0,
            n: 0,
            path: path.into(),
            start,
            end,
            at: None,
            step: None,
        }
    }

    #[test]
    fn verifies_the_window_edges_inclusively() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("w");
        std::fs::create_dir(&cwd).unwrap();
        let file = cwd.join("a.png");
        std::fs::write(&file, PNG).unwrap();
        set_mtime(&file, at_ms(ms(5)) + Duration::from_micros(400));
        let roots = Roots::new(tmp.path(), cwd.to_str().unwrap(), SID);
        let verify = |s, e| roots.verify(&cand("a.png", s, e)).map(|v| v.1);
        assert_eq!(verify(ms(5), ms(9)), Some("image/png"));
        assert_eq!(verify(ms(1), ms(5)), Some("image/png"));
        assert_eq!(verify(ms(6), ms(9)), None);
        assert_eq!(verify(ms(1), ms(4)), None);
    }

    #[test]
    fn rejects_files_outside_the_roots_by_symlink_or_path() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("w");
        let out = tmp.path().join("elsewhere");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("s.png"), PNG).unwrap();
        std::os::unix::fs::symlink(out.join("s.png"), cwd.join("link.png")).unwrap();
        std::fs::write(cwd.join("in.png"), PNG).unwrap();
        let m = std::fs::metadata(cwd.join("in.png"))
            .unwrap()
            .modified()
            .unwrap();
        let m = m
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let roots = Roots::new(tmp.path(), cwd.to_str().unwrap(), SID);
        let ok = |p: &str| roots.verify(&cand(p, m - 5000, m + 5000)).is_some();
        assert!(ok("in.png"));
        assert!(ok(cwd.join("in.png").to_str().unwrap()));
        assert!(!ok("link.png"));
        assert!(!ok(out.join("s.png").to_str().unwrap()));
        assert!(!ok("../elsewhere/s.png"));
    }

    #[test]
    fn rejects_wrong_magic_and_oversize_files() {
        let tmp = tempfile::tempdir().unwrap();
        let cwd = tmp.path().join("w");
        std::fs::create_dir(&cwd).unwrap();
        std::fs::write(cwd.join("text.png"), b"not an image at all").unwrap();
        std::fs::write(cwd.join("big.png"), PNG).unwrap();
        std::fs::File::options()
            .write(true)
            .open(cwd.join("big.png"))
            .unwrap()
            .set_len(MAX_FILE + 1)
            .unwrap();
        std::fs::write(cwd.join("max.png"), PNG).unwrap();
        std::fs::File::options()
            .write(true)
            .open(cwd.join("max.png"))
            .unwrap()
            .set_len(MAX_FILE)
            .unwrap();
        let roots = Roots::new(tmp.path(), cwd.to_str().unwrap(), SID);
        let now = ms(0) + 60_000_000_000;
        let ok = |p: &str| roots.verify(&cand(p, 0, now)).is_some();
        assert!(!ok("text.png"));
        assert!(!ok("big.png"));
        assert!(ok("max.png"));
    }

    #[test]
    fn accepts_downloads_and_the_session_temp_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        std::fs::write(home.join("Downloads/rec.gif"), b"GIF89a....").unwrap();
        let claude = tempfile::Builder::new()
            .prefix("claude-")
            .tempdir_in(std::env::temp_dir())
            .unwrap();
        let scratch = claude.path().join("-slug").join(SID).join("scratchpad");
        std::fs::create_dir_all(&scratch).unwrap();
        std::fs::write(scratch.join("p.webp"), b"RIFF\0\0\0\0WEBPVP8 ").unwrap();
        let other = claude.path().join("-slug").join("other-session");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("q.png"), PNG).unwrap();
        let roots = Roots::new(&home, "", SID);
        let all = (0, ms(0) + 60_000_000_000);
        let check = |p: &str| roots.verify(&cand(p, all.0, all.1)).map(|v| v.1);
        assert_eq!(check("~/Downloads/rec.gif"), Some("image/gif"));
        assert_eq!(
            check(scratch.join("p.webp").to_str().unwrap()),
            Some("image/webp")
        );
        assert_eq!(check(other.join("q.png").to_str().unwrap()), None);
    }

    fn codex_line(at: &str, kind: &str, payload: Value) -> String {
        let mut p = payload;
        p["type"] = kind.into();
        serde_json::json!({"timestamp": at, "type": "response_item", "payload": p}).to_string()
    }

    #[test]
    fn scans_codex_tool_output_images_with_the_call_name_and_step() {
        let data = base64::engine::general_purpose::STANDARD.encode(PNG);
        let url = format!("data:image/png;base64,{data}");
        let out = |id: &str| {
            codex_line(
                &t(4),
                "custom_tool_call_output",
                serde_json::json!({"call_id": id, "output": [
                    {"type":"input_text","text":"shot"},
                    {"type":"input_image","image_url": url, "detail":"high"},
                    {"type":"input_image","image_url": {"url": url}}]}),
            )
        };
        let steps = serde_json::json!({"steps":[{"text":"One","status":"completed"},{"text":"Two","status":"in_progress"}]});
        let lines = vec![
            codex_line(
                &t(1),
                "custom_tool_call",
                serde_json::json!({"call_id":"k1","name":"exec","input":"x"}),
            ),
            codex_line(
                &t(2),
                "function_call",
                serde_json::json!({"name":"mcp__session-map__update","call_id":"k0","arguments": steps.to_string()}),
            ),
            out("k1"),
            // Images a user attached to a prompt are not captures.
            codex_line(
                &t(5),
                "message",
                serde_json::json!({"role":"user","content":[{"type":"input_image","image_url": url}]}),
            ),
        ];
        let mut scan = CodexScan::default();
        let mut offsets = Vec::new();
        let mut at = 0u64;
        for l in &lines {
            offsets.push(at);
            scan.ingest_bytes(at, l.as_bytes(), None);
            at += l.len() as u64 + 1;
        }
        let ids: Vec<(String, &str, &str, Option<&str>)> = scan
            .found
            .iter()
            .map(|f| {
                (
                    f.id(),
                    f.label.as_str(),
                    f.media_type.as_str(),
                    f.step.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                (
                    format!("c.{}.0", offsets[2]),
                    "exec",
                    "image/png",
                    Some("Two")
                ),
                (
                    format!("c.{}.1", offsets[2]),
                    "exec",
                    "image/png",
                    Some("Two")
                ),
            ]
        );
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("rollout.jsonl");
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let (media, bytes) = read_codex_image(&path, offsets[2], 1).unwrap();
        assert_eq!((media.as_str(), bytes.as_slice()), ("image/png", PNG));
        assert!(read_codex_image(&path, offsets[2], 2).is_none());
        assert!(read_codex_image(&path, offsets[3], 0).is_none());
    }
}
