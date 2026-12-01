//! Time display shared by the views.

use chrono::{DateTime, Utc};

pub fn parse(iso: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// `just now`, `5m ago`, `3h ago`, `2d ago`, as the SPA's `relativeTime`.
pub fn relative(iso: &str, now: DateTime<Utc>) -> String {
    let Some(t) = parse(iso) else {
        return String::new();
    };
    let seconds = (now - t).num_seconds().max(0);
    if seconds < 60 {
        return "just now".into();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    format!("{}d ago", hours / 24)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_buckets() {
        let now = parse("2026-12-01T12:00:00Z").unwrap();
        assert_eq!(relative("2026-12-01T11:59:30Z", now), "just now");
        assert_eq!(relative("2026-12-01T11:55:00Z", now), "5m ago");
        assert_eq!(relative("2026-12-01T09:00:00Z", now), "3h ago");
        assert_eq!(relative("2026-11-29T12:00:00Z", now), "2d ago");
        assert_eq!(relative("2026-12-01T13:00:00Z", now), "just now");
        assert_eq!(relative("garbage", now), "");
    }
}
