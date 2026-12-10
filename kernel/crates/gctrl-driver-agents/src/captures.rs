//! Captures: images a run produced while it worked (spec § Captures).
//!
//! A transcript capture is an `image` block in a `tool_result`. The parser
//! keeps its position and label, not its pixels; [`read_image`] reads the
//! line again on demand. A posted capture is a file a process inside the run
//! sent to the kernel; [`Store`] keeps those under the captures directory.

use crate::text::clip;
use base64::Engine;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The graph lists at most this many captures: the newest.
pub const MAX_CAPTURES: usize = 300;
/// A posted capture is deleted this long after it was posted.
pub const KEEP: Duration = Duration::days(30);
/// Largest body `POST …/captures` accepts.
pub const MAX_BODY: usize = 20 * 1024 * 1024;
/// Longest `name`, and longest `caption` or `step`, in characters.
pub const NAME_MAX: usize = 120;
const TEXT_MAX: usize = 300;

/// A transcript line is parsed for captures only when it holds one of these.
pub const MARKERS: [&[u8]; 3] = [
    b"\"type\":\"image\"",
    b"\"name\":\"Read\"",
    b"\"name\":\"mcp__",
];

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

/// What a transcript says about its images, folded line by line.
#[derive(Debug, Default)]
pub struct CaptureScan {
    /// Byte offset the last parse reached (sub-agent files; the main
    /// transcript's offset lives with its task state).
    pub offset: u64,
    /// `tool_use_id` → (label, is a PDF read) for `Read` and MCP calls.
    tools: HashMap<String, (String, bool)>,
    pub found: Vec<Found>,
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

impl CaptureScan {
    /// Parse `raw` when it may hold a call or an image.
    pub fn ingest_bytes(&mut self, file: &str, offset: u64, raw: &[u8], step: Option<&str>) {
        if !MARKERS.iter().any(|m| memmem::find(raw, m).is_some()) {
            return;
        }
        if let Ok(line) = serde_json::from_slice::<Value>(raw) {
            self.ingest(file, offset, &line, step);
        }
    }

    /// Fold one parsed record. `step` is the step current at this record.
    pub fn ingest(&mut self, file: &str, offset: u64, line: &Value, step: Option<&str>) {
        match line.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                for block in crate::network::content(line) {
                    self.note_call(block);
                }
            }
            Some("user") => {
                let at = line
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .filter(|t| !t.is_empty());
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
            }
            _ => {}
        }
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

fn extension(media: &str) -> &'static str {
    match media {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        _ => "webp",
    }
}

/// One line of a run's `index.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Posted {
    /// `p.<hash>`.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub media_type: String,
    pub bytes: u64,
    /// RFC 3339.
    pub at: String,
}

/// Posted captures, one directory per run.
pub struct Store {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Mutex::new(()),
        }
    }

    fn run_dir(&self, run: &str) -> PathBuf {
        let safe: String = run
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        self.dir.join(safe)
    }

    fn file(dir: &Path, p: &Posted) -> PathBuf {
        let hash = p.id.strip_prefix("p.").unwrap_or(&p.id);
        dir.join(format!("{hash}.{}", extension(&p.media_type)))
    }

    fn entries(dir: &Path) -> Vec<Posted> {
        std::fs::read_to_string(dir.join("index.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn rewrite(dir: &Path, entries: &[Posted]) -> std::io::Result<()> {
        let body: String = entries
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .map(|l| l + "\n")
            .collect();
        let tmp = dir.join("index.jsonl.tmp");
        write_private(&tmp, body.as_bytes(), false)?;
        std::fs::rename(tmp, dir.join("index.jsonl"))
    }

    /// Delete the captures in `dir` posted 30 days before `now` or earlier.
    fn prune_dir(dir: &Path, now: DateTime<Utc>) {
        let all = Self::entries(dir);
        let (keep, old): (Vec<_>, Vec<_>) = all.iter().cloned().partition(|e| {
            DateTime::parse_from_rfc3339(&e.at).map_or(true, |t| now - t.with_timezone(&Utc) < KEEP)
        });
        if old.is_empty() {
            return;
        }
        for e in &old {
            let _ = std::fs::remove_file(Self::file(dir, e));
        }
        let _ = Self::rewrite(dir, &keep);
    }

    /// Delete expired captures of every run.
    pub fn prune_all(&self, now: DateTime<Utc>) {
        let _guard = self.lock.lock().expect("capture store lock");
        let Ok(runs) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for run in runs.flatten() {
            Self::prune_dir(&run.path(), now);
        }
    }

    /// The captures posted for `run`, oldest first, after pruning.
    pub fn list(&self, run: &str, now: DateTime<Utc>) -> Vec<Posted> {
        let _guard = self.lock.lock().expect("capture store lock");
        let dir = self.run_dir(run);
        Self::prune_dir(&dir, now);
        Self::entries(&dir)
    }

    /// Store `body` for `run`. The flag is false when the same bytes were
    /// posted to this run before; the stored entry returns unchanged.
    pub fn add(
        &self,
        run: &str,
        post: NewPost<'_>,
        now: DateTime<Utc>,
    ) -> std::io::Result<(Posted, bool)> {
        let _guard = self.lock.lock().expect("capture store lock");
        let hash = Sha256::digest(post.body);
        let id = format!("p.{}", &format!("{hash:x}")[..16]);
        let dir = self.run_dir(run);
        if let Some(found) = Self::entries(&dir).into_iter().find(|e| e.id == id) {
            return Ok((found, false));
        }
        make_private_dir(&dir)?;
        let entry = Posted {
            id,
            name: clip(post.name, NAME_MAX),
            caption: post
                .caption
                .map(|c| clip(c, TEXT_MAX))
                .filter(|c| !c.is_empty()),
            step: post
                .step
                .map(|s| clip(s, TEXT_MAX))
                .filter(|s| !s.is_empty()),
            media_type: post.media_type.to_string(),
            bytes: post.body.len() as u64,
            at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
        };
        write_private(&Self::file(&dir, &entry), post.body, false)?;
        let mut line = serde_json::to_string(&entry).map_err(std::io::Error::other)?;
        line.push('\n');
        write_private(&dir.join("index.jsonl"), line.as_bytes(), true)?;
        Ok((entry, true))
    }

    /// The media type and bytes of posted capture `id` of `run`.
    pub fn read(&self, run: &str, id: &str) -> Option<(String, Vec<u8>)> {
        let dir = self.run_dir(run);
        let entry = Self::entries(&dir).into_iter().find(|e| e.id == id)?;
        let bytes = std::fs::read(Self::file(&dir, &entry)).ok()?;
        Some((entry.media_type, bytes))
    }
}

/// A file to store.
pub struct NewPost<'a> {
    pub name: &'a str,
    pub caption: Option<&'a str>,
    pub step: Option<&'a str>,
    pub media_type: &'a str,
    pub body: &'a [u8],
}

fn make_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

fn write_private(path: &Path, body: &[u8], append: bool) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).mode(0o600);
    if append {
        opts.append(true);
    } else {
        opts.write(true).truncate(true);
    }
    opts.open(path)?.write_all(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

    #[test]
    fn sniffs_the_four_image_types() {
        assert_eq!(sniff(PNG), Some("image/png"));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff(b"GIF89a.."), Some("image/gif"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(sniff(b"<svg>"), None);
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), None);
    }

    fn post<'a>(name: &'a str, body: &'a [u8]) -> NewPost<'a> {
        NewPost {
            name,
            caption: Some("cap"),
            step: None,
            media_type: "image/png",
            body,
        }
    }

    #[test]
    fn stores_with_private_modes_and_dedupes_by_hash() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().join("caps"));
        let now = Utc::now();
        let (a, created) = store.add("claude:abc", post("a.png", PNG), now).unwrap();
        assert!(created);
        assert!(a.id.starts_with("p.") && a.id.len() == 18);
        let (b, created) = store
            .add("claude:abc", post("other.png", PNG), now)
            .unwrap();
        assert!(!created);
        assert_eq!(b.name, "a.png");
        assert_eq!(store.list("claude:abc", now).len(), 1);
        let run = tmp.path().join("caps/claude-abc");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&run), 0o700);
        assert_eq!(mode(&run.join("index.jsonl")), 0o600);
        assert_eq!(mode(&run.join(format!("{}.png", &a.id[2..]))), 0o600);
        assert_eq!(store.read("claude:abc", &a.id).unwrap().1, PNG);
        assert!(store.read("claude:other", &a.id).is_none());
    }

    #[test]
    fn prunes_captures_posted_thirty_days_ago() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path().to_path_buf());
        let now = Utc::now();
        let (old, _) = store
            .add("codex:x", post("old.png", PNG), now - Duration::days(31))
            .unwrap();
        let (fresh, _) = store
            .add(
                "codex:x",
                post("new.png", b"\x89PNG\r\n\x1a\nfresh"),
                now - Duration::days(29),
            )
            .unwrap();
        store.prune_all(now);
        let left = store.list("codex:x", now);
        assert_eq!(
            left.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec![fresh.id.as_str()]
        );
        assert!(store.read("codex:x", &old.id).is_none());
        assert!(!tmp
            .path()
            .join(format!("codex-x/{}.png", &old.id[2..]))
            .exists());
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
}
