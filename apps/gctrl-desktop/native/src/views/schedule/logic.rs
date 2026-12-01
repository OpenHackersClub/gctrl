//! Pure rules behind the Schedule view: grouping, sparkline windowing, KPI
//! math and formatting. Each ports the matching helper in
//! `apps/gctrl-board/web/src/pages/SchedulePage.tsx`.

use crate::kernel::api::schedule::{HealthCounts, Run, RunCounts, RunsQuery, Schedule};
use crate::ui::time;
use chrono::{DateTime, Duration, TimeZone, Utc};

/// The sparkline covers at most this many runs ...
pub const SPARK_RUNS: usize = 30;
/// ... started within this many days.
pub const SPARK_DAYS: i64 = 30;
/// Runs the detail drawer lists.
pub const DRAWER_RUNS: u32 = 50;

/// Routines grouped by the first dotted segment of their name (`audit.*`,
/// `gap.*`), or `other` when the name has none. Groups and rows sort by name.
pub fn group_by_prefix(schedules: &[Schedule]) -> Vec<(String, Vec<&Schedule>)> {
    let mut groups: Vec<(String, Vec<&Schedule>)> = Vec::new();
    for s in schedules {
        let prefix = match s.name.find('.') {
            Some(i) if i > 0 => &s.name[..i],
            _ => "other",
        };
        match groups.iter_mut().find(|(p, _)| p == prefix) {
            Some((_, rows)) => rows.push(s),
            None => groups.push((prefix.to_string(), vec![s])),
        }
    }
    groups.sort_by(|(a, _), (b, _)| locale_cmp(a, b));
    for (_, rows) in &mut groups {
        rows.sort_by(|a, b| locale_cmp(&a.name, &b.name));
    }
    groups
}

/// Case-insensitive first, like `localeCompare` for ASCII names.
fn locale_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

/// `since` as the SPA sends it: `Date.toISOString()`, millisecond precision.
pub fn iso_millis(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The sparkline's runs request: the last [`SPARK_RUNS`] runs started within
/// [`SPARK_DAYS`] days of `now`.
pub fn sparkline_query(now: DateTime<Utc>) -> RunsQuery {
    RunsQuery {
        since: Some(iso_millis(now - Duration::days(SPARK_DAYS))),
        status: None,
        limit: Some(SPARK_RUNS as u32),
    }
}

/// The drawer's runs request.
pub fn drawer_query() -> RunsQuery {
    RunsQuery {
        limit: Some(DRAWER_RUNS),
        ..Default::default()
    }
}

/// The runs a sparkline draws, oldest first so the rightmost bar is the most
/// recent: the newest [`SPARK_RUNS`] runs that started within [`SPARK_DAYS`]
/// days of `now`. Runs with an unparseable start time are dropped.
pub fn sparkline_window(runs: &[Run], now: DateTime<Utc>) -> Vec<&Run> {
    let since = now - Duration::days(SPARK_DAYS);
    let mut kept: Vec<(DateTime<Utc>, &Run)> = runs
        .iter()
        .filter_map(|r| time::parse(&r.started_at).map(|t| (t, r)))
        .filter(|(t, _)| *t >= since)
        .collect();
    kept.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    kept.truncate(SPARK_RUNS);
    kept.reverse();
    kept.into_iter().map(|(_, r)| r).collect()
}

/// Routines the Health KPI counts.
pub fn health_total(by: &HealthCounts) -> i64 {
    by.green + by.amber + by.red + by.pending + by.paused
}

/// Fires in the last 24 h.
pub fn runs_total(runs: &RunCounts) -> i64 {
    runs.success + runs.failure
}

/// Successful share of the last 24 h's fires, 0–100; 0 with no fires.
pub fn success_pct(runs: &RunCounts) -> f32 {
    let total = runs_total(runs);
    if total > 0 {
        runs.success as f32 / total as f32 * 100.0
    } else {
        0.0
    }
}

/// Signed distance from `now`: `+42s`, `-5m`, `+3h` (under 48 h), `-2d`.
/// Ports the SPA's `formatRelative`; an unparseable time reads `—`.
pub fn format_relative(iso: &str, now: DateTime<Utc>) -> String {
    let Some(t) = time::parse(iso) else {
        return "—".into();
    };
    let ms = (t - now).num_milliseconds();
    let abs = ms.unsigned_abs() as f64;
    let sec = (abs / 1000.0).round();
    let min = (sec / 60.0).round();
    let hr = (min / 60.0).round();
    let day = (hr / 24.0).round();
    let sign = if ms < 0 { "-" } else { "+" };
    if sec < 60.0 {
        format!("{sign}{sec}s")
    } else if min < 60.0 {
        format!("{sign}{min}m")
    } else if hr < 48.0 {
        format!("{sign}{hr}h")
    } else {
        format!("{sign}{day}d")
    }
}

/// `last: -5m` / `next: +3h`, or `—` when the kernel has no time.
pub fn relative_or_dash(iso: Option<&str>, now: DateTime<Utc>) -> String {
    iso.map_or_else(|| "—".into(), |t| format_relative(t, now))
}

/// A run's duration as the drawer shows it.
pub fn format_duration(ms: Option<i64>) -> String {
    ms.map_or_else(|| "—".into(), |ms| format!("{ms}ms"))
}

/// A run's start time in `tz`, `YYYY-MM-DD HH:MM:SS`.
pub fn format_stamp<Tz: TimeZone>(iso: &str, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    time::parse(iso).map_or_else(
        || iso.to_string(),
        |t| t.with_timezone(tz).format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// What an expanded run row shows: the error, else the response.
pub fn run_detail(run: &Run) -> Option<&str> {
    run.error_preview
        .as_deref()
        .or(run.response_preview.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::api::schedule::RunStatus;

    fn routine(name: &str) -> Schedule {
        serde_json::from_value(serde_json::json!({
            "id": name, "name": name, "cron": "* * * * *", "timeout_secs": 60,
            "enabled": true, "next_run_at": null, "last_run_at": null,
            "last_status": null, "last_response": null, "last_error": null,
            "run_count": 0, "failure_count": 0,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    fn run(id: &str, started_at: &str) -> Run {
        Run {
            id: id.into(),
            schedule_id: "s".into(),
            started_at: started_at.into(),
            finished_at: None,
            status: RunStatus::Success,
            fire_kind: "cron".into(),
            exit_code: None,
            http_status: None,
            response_preview: None,
            error_preview: None,
            duration_ms: None,
            created_at: started_at.into(),
        }
    }

    fn now() -> DateTime<Utc> {
        time::parse("2026-12-01T12:00:00Z").unwrap()
    }

    #[test]
    fn groups_by_first_dotted_segment_sorted() {
        let rows = [
            routine("gap.weekly"),
            routine("audit.zeta"),
            routine("standalone"),
            routine(".hidden"),
            routine("audit.alpha"),
            routine("Beta.x"),
        ];
        let groups = group_by_prefix(&rows);
        let shape: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|(p, rows)| (p.as_str(), rows.iter().map(|s| s.name.as_str()).collect()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("audit", vec!["audit.alpha", "audit.zeta"]),
                ("Beta", vec!["Beta.x"]),
                ("gap", vec!["gap.weekly"]),
                ("other", vec![".hidden", "standalone"]),
            ]
        );
    }

    #[test]
    fn sparkline_query_asks_for_30_runs_in_30_days() {
        let q = sparkline_query(now());
        assert_eq!(q.since.as_deref(), Some("2026-11-01T12:00:00.000Z"));
        assert_eq!(q.limit, Some(30));
        assert_eq!(q.status, None);
        assert_eq!(drawer_query().limit, Some(50));
    }

    #[test]
    fn sparkline_keeps_newest_30_within_30_days_oldest_first() {
        // 40 daily runs, newest first, the newest one hour ago.
        let runs: Vec<Run> = (0..40)
            .map(|d| {
                let t = now() - Duration::hours(1) - Duration::days(d);
                run(&format!("r{d}"), &t.to_rfc3339())
            })
            .collect();
        let shown = sparkline_window(&runs, now());
        // Days 0..=29 are within 30 days; day 30 is 30 d 1 h old.
        assert_eq!(shown.len(), 30);
        assert_eq!(shown.first().unwrap().id, "r29");
        assert_eq!(shown.last().unwrap().id, "r0");
    }

    #[test]
    fn sparkline_caps_at_30_runs() {
        let runs: Vec<Run> = (0..45)
            .map(|m| {
                let t = now() - Duration::minutes(m);
                run(&format!("r{m}"), &t.to_rfc3339())
            })
            .collect();
        let shown = sparkline_window(&runs, now());
        assert_eq!(shown.len(), 30);
        assert_eq!(shown.last().unwrap().id, "r0");
        assert_eq!(shown.first().unwrap().id, "r29");
    }

    #[test]
    fn sparkline_orders_unsorted_input_and_drops_bad_times() {
        let runs = [
            run("mid", "2026-11-20T00:00:00Z"),
            run("new", "2026-11-30T00:00:00Z"),
            run("bad", "not a time"),
            run("old", "2026-10-01T00:00:00Z"),
            run("first", "2026-11-02T00:00:00Z"),
        ];
        let ids: Vec<&str> = sparkline_window(&runs, now())
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(ids, ["first", "mid", "new"]);
    }

    #[test]
    fn kpi_math() {
        let by = HealthCounts {
            green: 3,
            amber: 1,
            red: 1,
            pending: 2,
            paused: 1,
        };
        assert_eq!(health_total(&by), 8);
        let runs = RunCounts {
            success: 3,
            failure: 1,
        };
        assert_eq!(runs_total(&runs), 4);
        assert_eq!(success_pct(&runs), 75.0);
        assert_eq!(success_pct(&RunCounts::default()), 0.0);
        assert_eq!(health_total(&HealthCounts::default()), 0);
    }

    #[test]
    fn relative_matches_the_spa() {
        let at = |s: i64| (now() + Duration::seconds(s)).to_rfc3339();
        assert_eq!(format_relative(&at(0), now()), "+0s");
        assert_eq!(format_relative(&at(42), now()), "+42s");
        assert_eq!(format_relative(&at(-59), now()), "-59s");
        assert_eq!(format_relative(&at(-5 * 60), now()), "-5m");
        // 89.5 min rounds to 90 m, which rounds to 2 h.
        assert_eq!(format_relative(&at(89 * 60 + 30), now()), "+2h");
        assert_eq!(format_relative(&at(47 * 3600), now()), "+47h");
        assert_eq!(format_relative(&at(-48 * 3600), now()), "-2d");
        assert_eq!(format_relative(&at(10 * 86_400), now()), "+10d");
        assert_eq!(format_relative("garbage", now()), "—");
        assert_eq!(relative_or_dash(None, now()), "—");
    }

    #[test]
    fn formats_duration_stamp_and_detail() {
        assert_eq!(format_duration(Some(7)), "7ms");
        assert_eq!(format_duration(None), "—");
        assert_eq!(
            format_stamp("2026-12-01T04:00:13.577967+00:00", &Utc),
            "2026-12-01 04:00:13"
        );
        let plus8 = chrono::FixedOffset::east_opt(8 * 3600).unwrap();
        assert_eq!(
            format_stamp("2026-12-01T20:00:00Z", &plus8),
            "2026-12-02 04:00:00"
        );
        assert_eq!(format_stamp("nope", &Utc), "nope");
        let mut r = run("x", "2026-12-01T00:00:00Z");
        assert_eq!(run_detail(&r), None);
        r.response_preview = Some("ok".into());
        assert_eq!(run_detail(&r), Some("ok"));
        r.error_preview = Some("boom".into());
        assert_eq!(run_detail(&r), Some("boom"));
    }
}
