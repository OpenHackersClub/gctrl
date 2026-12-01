//! Pure geometry for the Gantt view, ported from the SPA's
//! `lib/gantt-geom.ts`; the tests port `lib/__tests__/gantt-geom.test.ts`
//! case for case.
//!
//! Dates are `YYYY-MM-DD` strings anchored on the project's `range.min`.
//! Granularity is one day; there is no timezone math.

use chrono::{Days, NaiveDate};

pub const DEFAULT_SPAN_DAYS: i64 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ZoomMode {
    Day,
    Week,
    Month,
    Quarter,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomConfig {
    pub col_width: f32,
    /// Minimum drag distance before a move registers (px).
    pub min_drag_distance: f32,
    /// Snap unit in days.
    pub snap_days: i64,
}

impl ZoomMode {
    pub const ALL: [ZoomMode; 4] = [
        ZoomMode::Day,
        ZoomMode::Week,
        ZoomMode::Month,
        ZoomMode::Quarter,
    ];

    pub fn config(self) -> ZoomConfig {
        let (col_width, min_drag_distance, snap_days) = match self {
            ZoomMode::Day => (32., 8., 1),
            ZoomMode::Week => (96., 12., 1),
            ZoomMode::Month => (180., 12., 1),
            ZoomMode::Quarter => (120., 16., 7),
        };
        ZoomConfig {
            col_width,
            min_drag_distance,
            snap_days,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ZoomMode::Day => "day",
            ZoomMode::Week => "week",
            ZoomMode::Month => "month",
            ZoomMode::Quarter => "quarter",
        }
    }
}

// ── Date helpers ──────────────────────────────────────────────────────

/// Parse `YYYY-MM-DD`; anything else is `None`.
pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let b = s.as_bytes();
    let shaped = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && [0..4, 5..7, 8..10]
            .into_iter()
            .all(|r| b[r].iter().all(u8::is_ascii_digit));
    if !shaped {
        return None;
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

pub fn format_date(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// Days from `a` to `b`, negative when `b` is before `a`.
pub fn days_between(a: &str, b: &str) -> Option<i64> {
    Some((parse_date(b)? - parse_date(a)?).num_days())
}

pub fn add_days(date: &str, days: i64) -> Option<String> {
    let d = parse_date(date)?;
    let moved = if days >= 0 {
        d.checked_add_days(Days::new(days as u64))
    } else {
        d.checked_sub_days(Days::new(days.unsigned_abs()))
    }?;
    Some(format_date(moved))
}

// ── Bar rect ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub width: f32,
}

/// The bar's left edge and width in pixels.
///
/// - Both dates: anchored at `start`, width `(due − start + 1)` columns.
/// - Only `start`: `default_span_days` columns from `start`.
/// - Only `due`: anchored at `due − (default_span_days − 1)`.
/// - Neither (or an unparsable date): `None`; the issue belongs in the
///   Unscheduled tray.
pub fn bar_rect(
    start: Option<&str>,
    due: Option<&str>,
    range_min: &str,
    col_width: f32,
    default_span_days: i64,
) -> Option<Rect> {
    let (anchor, span_days) = match (start, due) {
        (None, None) => return None,
        (Some(s), Some(d)) => (s.to_string(), days_between(s, d)? + 1),
        (Some(s), None) => (s.to_string(), default_span_days),
        (None, Some(d)) => (add_days(d, -(default_span_days - 1))?, default_span_days),
    };
    let left_days = days_between(range_min, &anchor)?;
    Some(Rect {
        left: left_days as f32 * col_width,
        width: span_days.max(1) as f32 * col_width,
    })
}

// ── Snap ──────────────────────────────────────────────────────────────

/// Snap a pixel delta to the nearest `col_width * snap_days` step, in days.
/// Halves round up, as JavaScript's `Math.round` does.
pub fn snap_delta_days(delta_px: f32, col_width: f32, snap_days: i64) -> i64 {
    let unit_px = col_width * snap_days as f32;
    (delta_px / unit_px + 0.5).floor() as i64 * snap_days
}

// ── Column axis ───────────────────────────────────────────────────────

/// Days in `min..=max`.
pub fn range_days(min: &str, max: &str) -> i64 {
    days_between(min, max).map_or(0, |d| d + 1)
}

/// One tick per day from `min` to `max`, inclusive.
pub fn day_ticks(min: &str, max: &str) -> Vec<String> {
    (0..range_days(min, max).max(0))
        .filter_map(|i| add_days(min, i))
        .collect()
}

/// The date of the column under `x`. `grid_origin` is the `x` of the
/// column at `min`, scroll included. Out-of-range positions clamp to the
/// first or last day.
pub fn column_date_at(x: f32, grid_origin: f32, col_width: f32, min: &str, max: &str) -> String {
    let col = ((x - grid_origin) / col_width).floor() as i64;
    let clamped = col.clamp(0, (range_days(min, max) - 1).max(0));
    add_days(min, clamped).unwrap_or_else(|| min.to_string())
}

/// Per-press keyboard movement: one column per left/right arrow, one row
/// per up/down arrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowDeltas {
    pub col_width: f32,
    pub row_height: f32,
}

/// The coordinates after an arrow key, or `None` for any other key so the
/// default handler runs. `key` is a GPUI key name (`right`, `left`, `down`,
/// `up`).
pub fn grid_coordinate(key: &str, current: (f32, f32), d: ArrowDeltas) -> Option<(f32, f32)> {
    let (x, y) = current;
    match key {
        "right" => Some((x + d.col_width, y)),
        "left" => Some((x - d.col_width, y)),
        "down" => Some((x, y + d.row_height)),
        "up" => Some((x, y - d.row_height)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // describe("date helpers")

    #[test]
    fn days_between_is_an_integer_count() {
        assert_eq!(days_between("2026-05-01", "2026-05-01"), Some(0));
        assert_eq!(days_between("2026-05-01", "2026-05-14"), Some(13));
        assert_eq!(days_between("2026-05-14", "2026-05-01"), Some(-13));
    }

    #[test]
    fn add_days_round_trips() {
        assert_eq!(add_days("2026-05-01", 13).as_deref(), Some("2026-05-14"));
        assert_eq!(add_days("2026-05-14", -13).as_deref(), Some("2026-05-01"));
        assert_eq!(add_days("2026-02-28", 1).as_deref(), Some("2026-03-01"));
        assert_eq!(add_days("2025-12-31", 1).as_deref(), Some("2026-01-01"));
    }

    #[test]
    fn parse_date_rejects_malformed() {
        assert_eq!(parse_date("nope"), None);
        assert_eq!(parse_date("2026/05/01"), None);
    }

    // describe("barRect")

    const MIN: &str = "2026-05-01";
    const COL: f32 = 32.;

    fn rect(left: f32, width: f32) -> Option<Rect> {
        Some(Rect { left, width })
    }

    #[test]
    fn both_dates_anchor_at_start_with_inclusive_width() {
        let r = bar_rect(
            Some("2026-05-03"),
            Some("2026-05-07"),
            MIN,
            COL,
            DEFAULT_SPAN_DAYS,
        );
        assert_eq!(r, rect(2. * 32., 5. * 32.));
    }

    #[test]
    fn only_start_spans_default_days() {
        let r = bar_rect(Some("2026-05-01"), None, MIN, COL, DEFAULT_SPAN_DAYS);
        assert_eq!(r, rect(0., 3. * 32.));
    }

    #[test]
    fn only_due_anchors_at_due_minus_span_minus_one() {
        let r = bar_rect(None, Some("2026-05-10"), MIN, COL, DEFAULT_SPAN_DAYS);
        // span = 3 → left edge at 2026-05-08
        assert_eq!(r, rect(7. * 32., 3. * 32.));
    }

    #[test]
    fn no_dates_is_unscheduled() {
        assert_eq!(bar_rect(None, None, MIN, COL, DEFAULT_SPAN_DAYS), None);
    }

    #[test]
    fn same_day_bar_is_one_column_wide() {
        let r = bar_rect(
            Some("2026-05-05"),
            Some("2026-05-05"),
            MIN,
            COL,
            DEFAULT_SPAN_DAYS,
        );
        assert_eq!(r, rect(4. * 32., 32.));
    }

    #[test]
    fn zoom_mode_scales_by_col_width() {
        for mode in ZoomMode::ALL {
            let col = mode.config().col_width;
            let r = bar_rect(
                Some("2026-05-03"),
                Some("2026-05-07"),
                MIN,
                col,
                DEFAULT_SPAN_DAYS,
            )
            .unwrap();
            assert_eq!(r.left, 2. * col);
            assert_eq!(r.width, 5. * col);
        }
    }

    // describe("snapDeltaDays")

    #[test]
    fn snap_rounds_to_nearest_unit() {
        assert_eq!(snap_delta_days(0., 32., 1), 0);
        assert_eq!(snap_delta_days(15., 32., 1), 0);
        assert_eq!(snap_delta_days(17., 32., 1), 1);
        assert_eq!(snap_delta_days(-40., 32., 1), -1);
        assert_eq!(snap_delta_days(100., 32., 1), 3);
    }

    #[test]
    fn quarter_zoom_snaps_to_whole_weeks() {
        let col = ZoomMode::Quarter.config().col_width; // 120
        // snap unit is 7 * 120 = 840px
        assert_eq!(snap_delta_days(419., col, 7), 0);
        assert_eq!(snap_delta_days(421., col, 7), 7);
        assert_eq!(snap_delta_days(-841., col, 7), -7);
    }

    // describe("columnDateAt")

    const MAX: &str = "2026-05-10";

    #[test]
    fn column_date_at_resolves_x_to_a_date() {
        // origin 100, col 32 → x = 100 is day 0 = min
        assert_eq!(column_date_at(100., 100., 32., MIN, MAX), "2026-05-01");
        // 100 + 3 * 32 = 196 → day 3
        assert_eq!(column_date_at(196., 100., 32., MIN, MAX), "2026-05-04");
    }

    #[test]
    fn column_date_at_clamps_to_the_range() {
        assert_eq!(column_date_at(0., 100., 32., MIN, MAX), "2026-05-01");
        assert_eq!(column_date_at(9999., 100., 32., MIN, MAX), "2026-05-10");
    }

    // describe("gridCoordinateGetter")

    const DELTAS: ArrowDeltas = ArrowDeltas {
        col_width: 32.,
        row_height: 40.,
    };

    #[test]
    fn arrow_keys_move_one_column_or_row() {
        let base = (100., 100.);
        assert_eq!(grid_coordinate("right", base, DELTAS), Some((132., 100.)));
        assert_eq!(grid_coordinate("left", base, DELTAS), Some((68., 100.)));
        assert_eq!(grid_coordinate("down", base, DELTAS), Some((100., 140.)));
        assert_eq!(grid_coordinate("up", base, DELTAS), Some((100., 60.)));
    }

    #[test]
    fn other_keys_return_none() {
        assert_eq!(grid_coordinate("space", (100., 100.), DELTAS), None);
        assert_eq!(grid_coordinate("enter", (100., 100.), DELTAS), None);
    }

    // describe("axis")

    #[test]
    fn range_days_is_inclusive() {
        assert_eq!(range_days("2026-05-01", "2026-05-01"), 1);
        assert_eq!(range_days("2026-05-01", "2026-05-03"), 3);
    }

    #[test]
    fn day_ticks_returns_one_string_per_day() {
        assert_eq!(
            day_ticks("2026-05-01", "2026-05-04"),
            ["2026-05-01", "2026-05-02", "2026-05-03", "2026-05-04"]
        );
    }
}
