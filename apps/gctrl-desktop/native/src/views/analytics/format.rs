//! Number, time and text formatting for the Analytics view, matching the
//! SPA's `toFixed`, `toLocaleString` and `formatDuration` output.

use crate::kernel::api::analytics::SessionSummary;
use crate::ui::time;
use chrono::{DateTime, Local, Utc};

/// `$0.0123`.
pub fn cost(usd: f64) -> String {
    format!("${usd:.4}")
}

/// `1,234,567`.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `850ms`, `12s`, `3m 4s`, `2h 5m`.
pub fn duration(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let s = ms / 1000;
    if s < 60 {
        return format!("{s}s");
    }
    let m = s / 60;
    if m < 60 {
        return format!("{m}m {}s", s % 60);
    }
    format!("{}h {}m", m / 60, m % 60)
}

/// `512B`, `1.5KB`, `2.0MB`, `1.25GB`.
pub fn bytes(n: u64) -> String {
    const K: f64 = 1024.0;
    let f = n as f64;
    if f < K {
        format!("{n}B")
    } else if f < K * K {
        format!("{:.1}KB", f / K)
    } else if f < K * K * K {
        format!("{:.1}MB", f / K / K)
    } else {
        format!("{:.2}GB", f / K / K / K)
    }
}

/// `12.3%`.
pub fn percent(p: f64) -> String {
    format!("{p:.1}%")
}

/// A latency in milliseconds as the kernel sent it: `55290ms`, `147463.6ms`.
pub fn millis(ms: f64) -> String {
    format!("{ms}ms")
}

/// `1 model`, `2 models`.
pub fn count(n: usize, noun: &str) -> String {
    if n == 1 {
        format!("{n} {noun}")
    } else {
        format!("{n} {noun}s")
    }
}

/// The path of `url`, without query or fragment; `url` itself when it has
/// no scheme.
pub fn path_of(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let path = match rest.find('/') {
        Some(i) => &rest[i..],
        None => return "/".into(),
    };
    let end = path.find(['?', '#']).unwrap_or(path.len());
    path[..end].to_string()
}

/// A timestamp in local time, `2026-12-01 14:03:22`; the input when it
/// does not parse.
pub fn local_datetime(iso: &str) -> String {
    match time::parse(iso) {
        Some(t) => t
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string(),
        None => iso.to_string(),
    }
}

/// The local time of day, `14:03:22`.
pub fn local_time(iso: &str) -> String {
    match time::parse(iso) {
        Some(t) => t.with_timezone(&Local).format("%H:%M:%S").to_string(),
        None => iso.to_string(),
    }
}

/// Milliseconds since the epoch, or `None` when `iso` does not parse.
pub fn epoch_ms(iso: &str) -> Option<i64> {
    time::parse(iso).map(|t| t.timestamp_millis())
}

/// Wall time of a session: start to end, or start to `now` while running.
pub fn session_duration(s: &SessionSummary, now: DateTime<Utc>) -> i64 {
    let start = epoch_ms(&s.started_at).unwrap_or(now.timestamp_millis());
    let end = s
        .ended_at
        .as_deref()
        .and_then(epoch_ms)
        .unwrap_or(now.timestamp_millis());
    end - start
}

/// Prompt bodies longer than this collapse to a preview.
pub const PREVIEW_CHARS: usize = 300;

/// The text a prompt row shows, and whether the body is long enough to
/// toggle: the first 300 characters and `…` until expanded.
pub fn preview(content: &str, expanded: bool) -> (String, bool) {
    let long = content.chars().count() > PREVIEW_CHARS;
    if long && !expanded {
        let mut s: String = content.chars().take(PREVIEW_CHARS).collect();
        s.push('…');
        (s, true)
    } else {
        (content.to_string(), long)
    }
}

/// Lines `text` occupies when wrapped at `cols` characters.
pub fn wrapped_lines(text: &str, cols: usize) -> usize {
    let cols = cols.max(1);
    text.split('\n')
        .map(|line| line.chars().count().div_ceil(cols).max(1))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::api::analytics::SessionSummary;

    #[test]
    fn money_and_counts() {
        assert_eq!(cost(0.0), "$0.0000");
        assert_eq!(cost(1.23456), "$1.2346");
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(226384), "226,384");
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(count(1, "model"), "1 model");
        assert_eq!(count(0, "host"), "0 hosts");
        assert_eq!(percent(100.0), "100.0%");
        assert_eq!(percent(12.345), "12.3%");
        assert_eq!(millis(55290.0), "55290ms");
        assert_eq!(millis(147463.6), "147463.6ms");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(850), "850ms");
        assert_eq!(duration(12_400), "12s");
        assert_eq!(duration(184_000), "3m 4s");
        assert_eq!(duration(7_500_000), "2h 5m");
        assert_eq!(duration(-5), "0ms");
    }

    #[test]
    fn byte_sizes() {
        assert_eq!(bytes(512), "512B");
        assert_eq!(bytes(1536), "1.5KB");
        assert_eq!(bytes(2 * 1024 * 1024), "2.0MB");
        assert_eq!(bytes(1342177280), "1.25GB");
    }

    #[test]
    fn url_paths() {
        assert_eq!(path_of("https://api.example.com/v1/chat?x=1#f"), "/v1/chat");
        assert_eq!(path_of("https://api.example.com"), "/");
        assert_eq!(path_of("not a url"), "not a url");
    }

    #[test]
    fn session_durations_run_to_now_while_live() {
        let now = time::parse("2026-12-01T12:00:00Z").unwrap();
        let mut s = SessionSummary::placeholder("s", "a", "2026-12-01T11:58:00Z");
        assert_eq!(session_duration(&s, now), 120_000);
        s.ended_at = Some("2026-12-01T11:59:00Z".into());
        assert_eq!(session_duration(&s, now), 60_000);
    }

    #[test]
    fn previews_collapse_long_bodies() {
        let short = "hello";
        assert_eq!(preview(short, false), ("hello".into(), false));
        let long = "x".repeat(301);
        let (text, toggles) = preview(&long, false);
        assert!(toggles);
        assert_eq!(text.chars().count(), 301);
        assert!(text.ends_with('…'));
        assert_eq!(preview(&long, true).0, long);
    }

    #[test]
    fn wraps_lines() {
        assert_eq!(wrapped_lines("", 10), 1);
        assert_eq!(wrapped_lines("abc", 10), 1);
        assert_eq!(wrapped_lines(&"a".repeat(25), 10), 3);
        assert_eq!(wrapped_lines("a\n\nb", 10), 3);
    }

    #[test]
    fn unparsable_times_pass_through() {
        assert_eq!(local_datetime("soon"), "soon");
        assert_eq!(local_time("soon"), "soon");
        assert_eq!(local_datetime("2026-12-01T12:00:00Z").len(), 19);
    }
}
