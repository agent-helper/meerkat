//! The sidebar's view of the sessions a Host lists (`DesktopSnapshot.sessions`): what each
//! row's status is, which rows a filter shows, what they are called, and how they group by
//! project. Which project a session belongs to is the Host's (`SessionSummary.project_id`:
//! a worktree's goes to its main checkout's project, a folder of sessions without a project
//! to none); ordering is the desktop's.
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{DesktopProject, SessionSummary};

/// Which rows the sidebar shows; not persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    NeedsInput,
    ToReview,
    Running,
    Done,
    Archived,
}

/// What a row says of its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    NeedsInput,
    ToReview,
    Done,
    Archived,
}

/// `summary`'s status: archived first, then what waits on the user (an approval, an answer,
/// a Fork offered), a turn or a background command running, unread, else done.
pub fn status(summary: &SessionSummary) -> Status {
    let state = &summary.state;
    let offer = summary
        .presentation
        .as_ref()
        .is_some_and(|presentation| presentation.fork_offer);
    if state.archived {
        Status::Archived
    } else if state.waiting_approval || state.waiting_input || offer {
        Status::NeedsInput
    } else if state.running || state.background {
        Status::Running
    } else if state.unread {
        Status::ToReview
    } else {
        Status::Done
    }
}

impl Filter {
    /// In the order the sidebar lists them.
    pub const ALL: [Filter; 6] = [
        Filter::All,
        Filter::NeedsInput,
        Filter::ToReview,
        Filter::Running,
        Filter::Done,
        Filter::Archived,
    ];

    /// `All` is everything but archived rows, which only `Archived` shows.
    pub fn matches(self, status: Status) -> bool {
        match self {
            Filter::All => status != Status::Archived,
            Filter::NeedsInput => status == Status::NeedsInput,
            Filter::ToReview => status == Status::ToReview,
            Filter::Running => status == Status::Running,
            Filter::Done => status == Status::Done,
            Filter::Archived => status == Status::Archived,
        }
    }
}

/// What the list calls a session titled `title`: "New Thread" when it has none, and a
/// Fork says so after it.
pub fn title(summary: &SessionSummary, locale: Locale) -> String {
    let title = match summary.title.as_str() {
        "" => locale.text("New Thread", "新会话"),
        title => title,
    };
    let forked = summary
        .presentation
        .as_ref()
        .is_some_and(|presentation| presentation.forked);
    if forked {
        format!("{title}{}", locale.text(" (Fork)", "（Fork）"))
    } else {
        title.to_owned()
    }
}

/// Whether a session titled `title`, in project `project`, matches the sidebar's search
/// `query`: its title or its project's name holds the query, case and surrounding space
/// aside. An empty query matches everything.
#[cfg(test)]
pub fn query_matches(title: &str, project: Option<&str>, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || title.to_lowercase().contains(&query)
        || project.is_some_and(|project| project.to_lowercase().contains(&query))
}

/// Sidebar rows sharing one project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group<'a> {
    /// The listed project; `None` for the rows in no project.
    pub project: Option<&'a DesktopProject>,
    /// Newest `updated_ms` among its rows.
    pub updated_ms: i64,
    /// Newest first.
    pub rows: Vec<&'a SessionSummary>,
}

/// Groups `rows` under the listed `projects` by their project ID: projects with rows newest
/// first, then with `empty` the projects without rows by name, the no-project group last;
/// rows newest first. A row whose project is not listed joins the no-project group.
pub fn groups<'a>(
    mut rows: Vec<&'a SessionSummary>,
    projects: &'a [DesktopProject],
    empty: bool,
) -> Vec<Group<'a>> {
    // Stable: equal times keep the Host's order.
    rows.sort_by_key(|row| std::cmp::Reverse(row.updated_ms));
    let mut groups: Vec<Group<'a>> = Vec::new();
    let mut loose: Option<Group<'a>> = None;
    for row in rows {
        let project = row
            .project_id
            .as_deref()
            .and_then(|id| projects.iter().find(|project| project.id == id));
        let group = match project {
            Some(project) => {
                match groups
                    .iter()
                    .position(|group| group.project.is_some_and(|p| p.id == project.id))
                {
                    Some(at) => &mut groups[at],
                    None => {
                        groups.push(Group {
                            project: Some(project),
                            updated_ms: row.updated_ms,
                            rows: Vec::new(),
                        });
                        groups.last_mut().expect("just pushed")
                    }
                }
            }
            None => loose.get_or_insert_with(|| Group {
                project: None,
                updated_ms: row.updated_ms,
                rows: Vec::new(),
            }),
        };
        group.updated_ms = group.updated_ms.max(row.updated_ms);
        group.rows.push(row);
    }
    groups.sort_by(|a, b| {
        let id = |group: &Group| group.project.map(|p| p.id.clone());
        b.updated_ms
            .cmp(&a.updated_ms)
            .then_with(|| id(a).cmp(&id(b)))
    });
    if empty {
        let mut idle: Vec<Group<'a>> = projects
            .iter()
            .filter(|project| {
                !groups
                    .iter()
                    .any(|group| group.project.is_some_and(|p| p.id == project.id))
            })
            .map(|project| Group {
                project: Some(project),
                updated_ms: 0,
                rows: Vec::new(),
            })
            .collect();
        idle.sort_by(|a, b| a.project.map(|p| &p.name).cmp(&b.project.map(|p| &p.name)));
        groups.extend(idle);
    }
    groups.extend(loose);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::fixtures::{address, codex, project, summary};

    fn row(id: &str, project: Option<&str>, updated_ms: i64) -> SessionSummary {
        SessionSummary {
            project_id: project.map(Into::into),
            updated_ms,
            ..summary(&address(id), "")
        }
    }

    #[test]
    fn a_query_matches_the_title_or_the_project_ignoring_case_and_space() {
        assert!(query_matches("Fix relay reconnect", None, "  RELAY "));
        assert!(query_matches("修复托盘", Some("meerkat"), "托盘"));
        assert!(query_matches("abc", Some("Meerkat"), "meer"));
        assert!(!query_matches("abc", None, "x"));
        assert!(!query_matches("abc", Some("def"), "x"));
        assert!(query_matches("abc", None, ""));
        assert!(query_matches("abc", None, "   "));
    }

    #[test]
    fn groups_put_newest_projects_and_rows_first_and_no_project_last() {
        let rows = [
            SessionSummary {
                address: codex("a-old"),
                ..row("a-old", Some("/w/a"), 10)
            },
            row("b", Some("/w/b"), 30),
            row("none", None, 50),
            row("a-new", Some("/w/a"), 40),
        ];
        let projects = [project("/w/a", "a"), project("/w/b", "b")];
        let groups = groups(rows.iter().collect(), &projects, true);
        let shown: Vec<_> = groups
            .iter()
            .map(|group| {
                let ids: Vec<_> = group
                    .rows
                    .iter()
                    .map(|r| r.address.session_id.as_str())
                    .collect();
                (
                    group.project.map_or("", |p| p.name.as_str()),
                    group.updated_ms,
                    ids,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("a", 40, vec!["a-new", "a-old"]),
                ("b", 30, vec!["b"]),
                ("", 50, vec!["none"]),
            ]
        );
    }

    #[test]
    fn groups_keep_empty_projects_only_when_asked_and_unlisted_projects_join_no_project() {
        let rows = [row("a", Some("/a/app"), 10), row("x", Some("/gone"), 20)];
        let projects = [project("/a/app", "app"), project("/a/idle", "idle")];
        let ids = |empty| {
            groups(rows.iter().collect(), &projects, empty)
                .into_iter()
                .map(|group| group.project.map(|p| p.id.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(true),
            [Some("/a/app".to_owned()), Some("/a/idle".to_owned()), None]
        );
        assert_eq!(ids(false), [Some("/a/app".to_owned()), None]);
    }

    #[test]
    fn status_puts_archived_first_then_what_waits_then_running_then_unread() {
        let mut row = row("s", None, 1);
        assert_eq!(status(&row), Status::Done);
        row.state.unread = true;
        assert_eq!(status(&row), Status::ToReview);
        // The turn has ended, a background command still runs.
        row.state.background = true;
        assert_eq!(status(&row), Status::Running);
        row.state.background = false;
        row.state.running = true;
        assert_eq!(status(&row), Status::Running);
        row.state.waiting_input = true;
        assert_eq!(status(&row), Status::NeedsInput);
        row.state.archived = true;
        assert_eq!(status(&row), Status::Archived);
        let mut offered = super::tests::row("o", None, 1);
        offered.presentation.as_mut().unwrap().fork_offer = true;
        assert_eq!(status(&offered), Status::NeedsInput);
        assert!(Filter::All.matches(Status::Done) && !Filter::All.matches(Status::Archived));
        assert!(Filter::Archived.matches(Status::Archived));
    }

    #[test]
    fn titles_name_the_untitled_and_mark_a_fork() {
        let mut row = row("s", None, 1);
        assert_eq!(title(&row, Locale::English), "New Thread");
        assert_eq!(title(&row, Locale::Chinese), "新会话");
        row.title = "Fix".into();
        row.presentation.as_mut().unwrap().forked = true;
        assert_eq!(title(&row, Locale::English), "Fix (Fork)");
        assert_eq!(title(&row, Locale::Chinese), "Fix（Fork）");
    }
}
