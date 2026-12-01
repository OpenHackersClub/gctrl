//! The board SPA's path grammar (`apps/gctrl-board/web/src/hooks/useRoute.ts`),
//! so `gctrl://` links and window routes resolve to the same screens. The
//! tests port `useRoute.test.ts` case for case.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardView {
    Kanban,
    Gantt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyticsTab {
    Overview,
    Sessions,
    Usage,
    Evals,
    Contributions,
}

impl AnalyticsTab {
    pub const ALL: [AnalyticsTab; 5] = [
        AnalyticsTab::Overview,
        AnalyticsTab::Sessions,
        AnalyticsTab::Usage,
        AnalyticsTab::Evals,
        AnalyticsTab::Contributions,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            AnalyticsTab::Overview => "overview",
            AnalyticsTab::Sessions => "sessions",
            AnalyticsTab::Usage => "usage",
            AnalyticsTab::Evals => "evals",
            AnalyticsTab::Contributions => "contributions",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AnalyticsTab::Overview => "Overview",
            AnalyticsTab::Sessions => "Sessions",
            AnalyticsTab::Usage => "Usage",
            AnalyticsTab::Evals => "Evals",
            AnalyticsTab::Contributions => "Contributions",
        }
    }

    fn from_slug(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.slug() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Board {
        project: Option<String>,
        view: BoardView,
    },
    Analytics {
        tab: AnalyticsTab,
        session_id: Option<String>,
    },
    /// `/settings/macos-spaces`, the only settings section.
    Settings,
    Schedule {
        name: Option<String>,
        run_id: Option<String>,
    },
    Agents,
    NewAgent,
}

/// The page a route shows, for the sidebar and the window title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Board,
    Agents,
    NewAgent,
    Analytics,
    Schedule,
    Settings,
}

static ANALYTICS_SESSION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/analytics/sessions/([^/]+)").unwrap());
static ANALYTICS_TAB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^/analytics/(overview|sessions|usage|evals|contributions)/?$").unwrap()
});
static SCHEDULE_RUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/schedule/([^/]+)/runs/([^/]+)/?$").unwrap());
static SCHEDULE_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/schedule/([^/]+)/?$").unwrap());
static INBOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/inbox(/|$)").unwrap());
static PROJECT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/projects/([^/]+?)(?:/(gantt))?/?$").unwrap());

fn is(path: &str, base: &str) -> bool {
    path == base || path.strip_suffix('/') == Some(base)
}

impl Route {
    pub fn parse(path: &str) -> Route {
        if is(path, "/agents/new") {
            return Route::NewAgent;
        }
        if is(path, "/agents") {
            return Route::Agents;
        }
        if let Some(c) = ANALYTICS_SESSION.captures(path) {
            return Route::Analytics {
                tab: AnalyticsTab::Sessions,
                session_id: Some(c[1].to_string()),
            };
        }
        if let Some(c) = ANALYTICS_TAB.captures(path) {
            return Route::Analytics {
                tab: AnalyticsTab::from_slug(&c[1]).unwrap_or(AnalyticsTab::Overview),
                session_id: None,
            };
        }
        if is(path, "/analytics") {
            return Route::Analytics {
                tab: AnalyticsTab::Overview,
                session_id: None,
            };
        }
        if is(path, "/settings/macos-spaces") {
            return Route::Settings;
        }
        if let Some(c) = SCHEDULE_RUN.captures(path) {
            return Route::Schedule {
                name: Some(c[1].to_string()),
                run_id: Some(c[2].to_string()),
            };
        }
        if let Some(c) = SCHEDULE_NAME.captures(path) {
            return Route::Schedule {
                name: Some(c[1].to_string()),
                run_id: None,
            };
        }
        if is(path, "/schedule") {
            return Route::Schedule {
                name: None,
                run_id: None,
            };
        }
        // The inbox is deprecated (gctrl-inbox.md); its links open the agents
        // board, whose Needs you column lists open requests.
        if INBOX.is_match(path) {
            return Route::Agents;
        }
        if let Some(c) = PROJECT.captures(path) {
            return Route::Board {
                project: Some(c[1].to_string()),
                view: if c.get(2).is_some() {
                    BoardView::Gantt
                } else {
                    BoardView::Kanban
                },
            };
        }
        Route::Board {
            project: None,
            view: BoardView::Kanban,
        }
    }

    /// The canonical path; `Route::parse(&r.path()) == r`.
    pub fn path(&self) -> String {
        match self {
            Route::Board { project: None, .. } => "/".into(),
            Route::Board {
                project: Some(p),
                view: BoardView::Kanban,
            } => format!("/projects/{p}"),
            Route::Board {
                project: Some(p),
                view: BoardView::Gantt,
            } => format!("/projects/{p}/gantt"),
            Route::Analytics {
                session_id: Some(id),
                ..
            } => format!("/analytics/sessions/{id}"),
            Route::Analytics {
                tab: AnalyticsTab::Overview,
                session_id: None,
            } => "/analytics".into(),
            Route::Analytics {
                tab,
                session_id: None,
            } => format!("/analytics/{}", tab.slug()),
            Route::Settings => "/settings/macos-spaces".into(),
            Route::Schedule {
                name: Some(n),
                run_id: Some(r),
            } => format!("/schedule/{n}/runs/{r}"),
            Route::Schedule {
                name: Some(n),
                run_id: None,
            } => format!("/schedule/{n}"),
            Route::Schedule { name: None, .. } => "/schedule".into(),
            Route::Agents => "/agents".into(),
            Route::NewAgent => "/agents/new".into(),
        }
    }

    pub fn page(&self) -> Page {
        match self {
            Route::Board { .. } => Page::Board,
            Route::Analytics { .. } => Page::Analytics,
            Route::Settings => Page::Settings,
            Route::Schedule { .. } => Page::Schedule,
            Route::Agents => Page::Agents,
            Route::NewAgent => Page::NewAgent,
        }
    }

    /// The window title suffix, matching the SPA's document titles.
    pub fn title(&self) -> &'static str {
        match self {
            Route::Board {
                view: BoardView::Gantt,
                ..
            } => "gantt",
            Route::Board { .. } => "board",
            Route::Analytics { .. } => "analytics",
            Route::Settings => "settings",
            Route::Schedule { .. } => "schedule",
            Route::Agents => "agents",
            Route::NewAgent => "new agent",
        }
    }
}

impl Default for Route {
    fn default() -> Self {
        Route::Agents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(project: Option<&str>, view: BoardView) -> Route {
        Route::Board {
            project: project.map(str::to_string),
            view,
        }
    }

    fn schedule(name: Option<&str>, run_id: Option<&str>) -> Route {
        Route::Schedule {
            name: name.map(str::to_string),
            run_id: run_id.map(str::to_string),
        }
    }

    #[test]
    fn schedule_routes() {
        assert_eq!(Route::parse("/schedule"), schedule(None, None));
        assert_eq!(Route::parse("/schedule/"), schedule(None, None));
        assert_eq!(
            Route::parse("/schedule/audit.codebase"),
            schedule(Some("audit.codebase"), None)
        );
        assert_eq!(
            Route::parse("/schedule/audit.codebase/runs/abc-123"),
            schedule(Some("audit.codebase"), Some("abc-123"))
        );
    }

    #[test]
    fn schedule_name_does_not_shadow_analytics_sessions() {
        assert_eq!(
            Route::parse("/analytics/sessions/sess-1"),
            Route::Analytics {
                tab: AnalyticsTab::Sessions,
                session_id: Some("sess-1".into())
            }
        );
    }

    #[test]
    fn deprecated_inbox_links_open_the_agents_board() {
        assert_eq!(Route::parse("/inbox"), Route::Agents);
        assert_eq!(Route::parse("/inbox/"), Route::Agents);
        assert_eq!(Route::parse("/inbox/thread-123"), Route::Agents);
        assert_eq!(Route::parse("/inboxes"), board(None, BoardView::Kanban));
    }

    #[test]
    fn existing_routes_still_parse() {
        assert_eq!(Route::parse("/"), board(None, BoardView::Kanban));
        assert_eq!(
            Route::parse("/analytics"),
            Route::Analytics {
                tab: AnalyticsTab::Overview,
                session_id: None
            }
        );
        assert_eq!(
            Route::parse("/analytics/usage"),
            Route::Analytics {
                tab: AnalyticsTab::Usage,
                session_id: None
            }
        );
        assert_eq!(Route::parse("/settings/macos-spaces"), Route::Settings);
        assert_eq!(
            Route::parse("/projects/BACK"),
            board(Some("BACK"), BoardView::Kanban)
        );
        assert_eq!(
            Route::parse("/projects/BACK/gantt/"),
            board(Some("BACK"), BoardView::Gantt)
        );
    }

    #[test]
    fn unknown_paths_fall_back_to_the_board() {
        assert_eq!(Route::parse("/garbage"), board(None, BoardView::Kanban));
        assert_eq!(Route::parse("/scheduler"), board(None, BoardView::Kanban));
    }

    #[test]
    fn agents_routes() {
        assert_eq!(Route::parse("/agents"), Route::Agents);
        assert_eq!(Route::parse("/agents/"), Route::Agents);
        assert_eq!(Route::parse("/agentsx"), board(None, BoardView::Kanban));
        assert_eq!(Route::parse("/agents/new"), Route::NewAgent);
        assert_eq!(Route::parse("/agents/new/"), Route::NewAgent);
    }

    #[test]
    fn path_round_trips() {
        for p in [
            "/",
            "/projects/BACK",
            "/projects/BACK/gantt",
            "/analytics",
            "/analytics/evals",
            "/analytics/sessions/s1",
            "/settings/macos-spaces",
            "/schedule",
            "/schedule/a.b",
            "/schedule/a.b/runs/r1",
            "/agents",
            "/agents/new",
        ] {
            assert_eq!(Route::parse(p).path(), p);
        }
    }
}
