//! Status and priority colours and labels, from the SPA's `KanbanBoard`,
//! `IssueCard`, `IssueDetailPanel` and `GanttBoard`.

use crate::kernel::api::board::IssueStatus;
use crate::ui::hue;
use chrono::Local;
use gpui_kit::{Hsla, rgb};

/// The five kanban columns, in order. Cancelled issues have no column.
pub const VISIBLE_STATUSES: [IssueStatus; 5] = [
    IssueStatus::Backlog,
    IssueStatus::Todo,
    IssueStatus::InProgress,
    IssueStatus::InReview,
    IssueStatus::Done,
];

/// Column and status accent (`COLUMN_ACCENT`, `STATUS_COLOR`).
pub fn status_color(status: IssueStatus) -> Hsla {
    match status {
        IssueStatus::Backlog => hue::zinc(600),
        IssueStatus::Todo => hue::sky(),
        IssueStatus::InProgress => rgb(0xf59e0b).into(),
        IssueStatus::InReview => hue::violet(),
        IssueStatus::Done => hue::emerald(),
        IssueStatus::Cancelled => rgb(0xf43f5e).into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Priority {
    Urgent,
    High,
    Medium,
    Low,
    None,
}

impl Priority {
    /// `PRIORITY_ORDER`.
    pub const ORDER: [Priority; 5] = [
        Priority::Urgent,
        Priority::High,
        Priority::Medium,
        Priority::Low,
        Priority::None,
    ];

    /// The kernel stores free text; anything unknown reads as `none`.
    pub fn parse(s: &str) -> Self {
        match s {
            "urgent" => Priority::Urgent,
            "high" => Priority::High,
            "medium" => Priority::Medium,
            "low" => Priority::Low,
            _ => Priority::None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Urgent => "urgent",
            Priority::High => "high",
            Priority::Medium => "medium",
            Priority::Low => "low",
            Priority::None => "none",
        }
    }

    /// The card badge (`PRIORITY_LABELS`); empty for `none`.
    pub fn badge(self) -> &'static str {
        match self {
            Priority::Urgent => "URG",
            Priority::High => "HI",
            Priority::Medium => "MED",
            Priority::Low => "LO",
            Priority::None => "",
        }
    }

    /// The create dialog's toggle label: the first three letters, or `-`.
    pub fn toggle_label(self) -> &'static str {
        match self {
            Priority::Urgent => "URG",
            Priority::High => "HIG",
            Priority::Medium => "MED",
            Priority::Low => "LOW",
            Priority::None => "-",
        }
    }

    pub fn color(self) -> Hsla {
        match self {
            Priority::Urgent => rgb(0xf43f5e).into(),
            Priority::High => rgb(0xf97316).into(),
            Priority::Medium => hue::amber(),
            Priority::Low => hue::sky(),
            Priority::None => hue::zinc(600),
        }
    }
}

/// `> ` for agents, `@ ` for humans, as the SPA prefixes actor names.
pub fn actor_prefix(kind: Option<&str>) -> &'static str {
    if kind == Some("agent") { ">" } else { "@" }
}

/// `12345` → `12,345`, as `toLocaleString()` renders it in `en-US`.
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

/// `toLocaleDateString()` in `en-US`, in local time: `5/3/2026`.
pub fn local_date(iso: &str) -> String {
    crate::ui::time::parse(iso)
        .map(|t| t.with_timezone(&Local).format("%-m/%-d/%Y").to_string())
        .unwrap_or_default()
}

/// `toLocaleString()` in `en-US`, in local time: `5/3/2026, 2:05:09 PM`.
pub fn local_date_time(iso: &str) -> String {
    crate::ui::time::parse(iso)
        .map(|t| {
            t.with_timezone(&Local)
                .format("%-m/%-d/%Y, %-I:%M:%S %p")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_priority_reads_as_none() {
        assert_eq!(Priority::parse("high"), Priority::High);
        assert_eq!(Priority::parse(""), Priority::None);
        assert_eq!(Priority::parse("P1"), Priority::None);
    }

    #[test]
    fn thousands_groups_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
