//! Cross-Host Git status aggregation for workspace overview and per-project alignment.
use super::*;
use meerkat_protocol::view::WorkspaceStatus;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProjectAlignment {
    /// Fewer than two locations have a loaded Git status.
    NotEnoughData,
    /// All loaded locations share the same branch (or detached HEAD) and commit.
    Aligned { branch: String },
    /// All loaded locations are on the same branch, but at different commits.
    CommitsDiffer { branch: String },
    /// Loaded locations are checked out on different branches.
    BranchesDiffer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WorkspaceGitOverview {
    pub total_locations: usize,
    pub loaded_locations: usize,
    pub offline_locations: usize,
    pub dirty_locations: usize,
    pub ahead_locations: usize,
    pub behind_locations: usize,
    pub diverged_projects: usize,
    pub linked_worktrees: usize,
}

pub(super) fn project_alignment(state: &State, project: &Project) -> ProjectAlignment {
    let loaded: Vec<&WorkspaceStatus> = project
        .bindings()
        .iter()
        .filter_map(|binding| state.workspace_git.statuses.get(binding))
        .collect();
    if loaded.len() < 2 {
        return ProjectAlignment::NotEnoughData;
    }
    let first = loaded[0];
    let same_branch = loaded.iter().all(|status| status.branch == first.branch);
    let same_head = loaded
        .iter()
        .all(|status| !status.head.is_empty() && status.head == first.head);
    if !same_branch {
        ProjectAlignment::BranchesDiffer
    } else if !same_head {
        ProjectAlignment::CommitsDiffer {
            branch: first.branch.clone(),
        }
    } else {
        ProjectAlignment::Aligned {
            branch: first.branch.clone(),
        }
    }
}

pub(super) fn workspace_overview(state: &State, workspace: &Workspace) -> WorkspaceGitOverview {
    let mut overview = WorkspaceGitOverview::default();
    for project in workspace.projects() {
        if matches!(
            project_alignment(state, project),
            ProjectAlignment::BranchesDiffer | ProjectAlignment::CommitsDiffer { .. }
        ) {
            overview.diverged_projects += 1;
        }
        for binding in project.bindings() {
            overview.total_locations += 1;
            let online =
                HostId::new(binding.key().0).is_ok_and(|host| state.workspace_online(&host));
            if !online {
                overview.offline_locations += 1;
            }
            if let Some(status) = state.workspace_git.statuses.get(binding) {
                overview.loaded_locations += 1;
                if !status.files.is_empty() {
                    overview.dirty_locations += 1;
                }
                if status.ahead > 0 {
                    overview.ahead_locations += 1;
                }
                if status.behind > 0 {
                    overview.behind_locations += 1;
                }
                overview.linked_worktrees += status.worktrees.len().saturating_sub(1);
            }
        }
    }
    overview
}

/// Returns `(is_linked_worktree, linked_worktree_count)` for `binding_path` given
/// `git worktree list --porcelain` paths (where index 0 is the main worktree).
pub(super) fn worktree_info(binding_path: &str, worktrees: &[String]) -> (bool, usize) {
    let linked_count = worktrees.len().saturating_sub(1);
    if linked_count == 0 {
        return (false, 0);
    }
    let norm = |path: &str| {
        let trimmed = path.trim_end_matches(['/', '\\']).replace('\\', "/");
        if let Some(rest) = trimmed.strip_prefix("/private/") {
            format!("/{rest}")
        } else {
            trimmed
        }
    };
    let current = norm(binding_path);
    let main = norm(&worktrees[0]);
    let is_linked = current != main
        && worktrees[1..]
            .iter()
            .any(|candidate| norm(candidate) == current);
    (is_linked, linked_count)
}

pub(super) fn badge(text: impl Into<SharedString>, color: Hsla, cx: &App) -> Div {
    div()
        .flex_none()
        .text_xs()
        .font_normal()
        .rounded_sm()
        .px_2()
        .py(px(1.))
        .bg(cx.theme().secondary)
        .text_color(color)
        .child(text.into())
}

pub(super) fn project_alignment_badge(
    state: &State,
    project: &Project,
    locale: Locale,
    cx: &App,
) -> Option<Div> {
    let branch_label = |branch: &str| {
        if branch.is_empty() {
            "HEAD".to_owned()
        } else {
            branch.to_owned()
        }
    };
    match project_alignment(state, project) {
        ProjectAlignment::NotEnoughData => None,
        ProjectAlignment::Aligned { branch } => {
            let label = match locale {
                Locale::Chinese => format!("已对齐 · {}", branch_label(&branch)),
                Locale::English => format!("Aligned · {}", branch_label(&branch)),
            };
            Some(badge(label, cx.theme().success, cx))
        }
        ProjectAlignment::CommitsDiffer { branch } => {
            let label = match locale {
                Locale::Chinese => format!("提交不一致 · {}", branch_label(&branch)),
                Locale::English => format!("Commits differ · {}", branch_label(&branch)),
            };
            Some(badge(label, cx.theme().warning, cx))
        }
        ProjectAlignment::BranchesDiffer => Some(badge(
            locale.text("Branches differ", "分支不一致"),
            cx.theme().warning,
            cx,
        )),
    }
}

pub(super) fn overview_row(
    state: &State,
    workspace: &Workspace,
    locale: Locale,
    cx: &App,
) -> Option<Div> {
    let overview = workspace_overview(state, workspace);
    if overview.total_locations == 0 {
        return None;
    }
    let mut chips: Vec<Div> = Vec::new();
    if overview.loaded_locations == 0 {
        chips.push(badge(
            locale.text("Git status not loaded yet", "尚未读取 Git 状态"),
            cx.theme().muted_foreground,
            cx,
        ));
    } else {
        if overview.diverged_projects > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 个项目未对齐", overview.diverged_projects),
                Locale::English => format!("{} diverged", overview.diverged_projects),
            };
            chips.push(badge(label, cx.theme().warning, cx));
        }
        if overview.dirty_locations > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 处有未提交改动", overview.dirty_locations),
                Locale::English => format!("{} dirty", overview.dirty_locations),
            };
            chips.push(badge(label, cx.theme().warning, cx));
        }
        if overview.ahead_locations > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 处领先 ↑", overview.ahead_locations),
                Locale::English => format!("{} ahead ↑", overview.ahead_locations),
            };
            chips.push(badge(label, cx.theme().success, cx));
        }
        if overview.behind_locations > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 处落后 ↓", overview.behind_locations),
                Locale::English => format!("{} behind ↓", overview.behind_locations),
            };
            chips.push(badge(label, cx.theme().warning, cx));
        }
        if overview.linked_worktrees > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 个 Worktree", overview.linked_worktrees),
                Locale::English => format!(
                    "{} {}",
                    overview.linked_worktrees,
                    if overview.linked_worktrees == 1 {
                        "worktree"
                    } else {
                        "worktrees"
                    }
                ),
            };
            chips.push(badge(label, cx.theme().muted_foreground, cx));
        }
        if overview.offline_locations > 0 {
            let label = match locale {
                Locale::Chinese => format!("{} 处离线", overview.offline_locations),
                Locale::English => format!("{} offline", overview.offline_locations),
            };
            chips.push(badge(label, cx.theme().muted_foreground, cx));
        }
        if chips.is_empty() {
            chips.push(badge(
                locale.text("All aligned · Clean", "全部已对齐 · 工作区干净"),
                cx.theme().success,
                cx,
            ));
        }
    }
    Some(
        settings::row()
            .min_h(px(40.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(chips),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(match locale {
                        Locale::Chinese => format!(
                            "已读取 {}/{} 处状态",
                            overview.loaded_locations, overview.total_locations
                        ),
                        Locale::English => format!(
                            "{}/{} checked",
                            overview.loaded_locations, overview.total_locations
                        ),
                    }),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::worktree_info;

    #[test]
    fn worktree_info_distinguishes_main_and_linked_worktrees() {
        let trees = vec![
            "/Users/me/repo".to_owned(),
            "/Users/me/worktrees/feat-a/repo".to_owned(),
            "/Users/me/worktrees/feat-b/repo".to_owned(),
        ];
        assert_eq!(worktree_info("/Users/me/repo", &trees), (false, 2));
        assert_eq!(
            worktree_info("/Users/me/worktrees/feat-a/repo/", &trees),
            (true, 2)
        );
        assert_eq!(worktree_info("/Users/me/repo", &trees[..1]), (false, 0));
    }
}
