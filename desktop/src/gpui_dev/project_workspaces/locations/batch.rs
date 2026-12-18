//! Clone an explicit selection of workspace projects beneath one Host's trusted root.
use super::*;
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::DeviceRole;
use std::sync::Arc;

struct Source {
    project: u64,
    name: String,
    url: String,
    branch: String,
    branches: Vec<String>,
}

impl Source {
    fn selected_branch<'a>(&'a self, choices: &'a HashMap<u64, String>) -> &'a str {
        selected_branch(&self.branches, choices.get(&self.project), &self.branch)
    }
}

fn sources(state: &State, workspace: u64, target: &HostId) -> Vec<Source> {
    let Some(workspace) = state.config.project_workspaces.get(workspace) else {
        return Vec::new();
    };
    workspace
        .projects()
        .iter()
        .filter_map(|project| {
            if project
                .bindings()
                .iter()
                .any(|binding| binding.key().0 == target.as_str())
            {
                return None;
            }
            let status = project.bindings().iter().find_map(|binding| {
                let status = state.workspace_git.statuses.get(binding)?;
                (!status.remote_url.is_empty()).then_some(status)
            })?;
            Some(Source {
                project: project.id(),
                name: project.name().to_owned(),
                url: status.remote_url.clone(),
                branch: status.branch.clone(),
                branches: clone_branches(state, project.bindings(), &status.remote_url),
            })
        })
        .collect()
}

pub(in super::super) fn button(
    view: &Conversation,
    workspace: u64,
    cx: &mut Context<Conversation>,
) -> Button {
    Button::new("sync-workspace-projects")
        .small()
        .outline()
        .label(view.state.locale().text("Sync projects", "批量同步项目"))
        .on_click(cx.listener(move |view, _, window, cx| open(view, workspace, window, cx)))
}

fn open(
    view: &mut Conversation,
    workspace: u64,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let locale = view.state.locale();
    let hosts = view
        .state
        .used_hosts()
        .into_iter()
        .filter_map(|host| {
            let id = host.id?;
            if view.state.hosts.local_id() == Some(&id) || !view.state.workspace_online(&id) {
                return None;
            }
            let slot = view.state.hosts.slot(&id)?;
            (slot.client.welcome.role == DeviceRole::Owner).then_some((id, host.name))
        })
        .collect::<Vec<_>>();
    for (id, _) in &hosts {
        send(view, GitAction::Roots(id.clone()), window, cx);
    }
    let destination = cx.new(|_| CloneDraft {
        source: 0,
        host: 0,
        root: 0,
    });
    let branch_selections = cx.new(|_| HashMap::<u64, String>::new());
    let selections = cx.new(|_| HashSet::<u64>::new());
    let owner = cx.weak_entity();
    window.open_dialog(cx, move |dialog, _, cx| {
        let current = destination.read(cx);
        let target = hosts.get(current.host);
        let conversation = owner.upgrade();
        let state = conversation.as_ref().map(|view| &view.read(cx).state);
        let roots = state
            .zip(target)
            .and_then(|(state, (id, _))| state.workspace_git.roots.get(id))
            .cloned()
            .unwrap_or_default();
        let root = roots.get(current.root);
        let available: Arc<[Source]> = state
            .zip(target)
            .map(|(state, (id, _))| sources(state, workspace, id).into())
            .unwrap_or_default();
        let mut body = div().flex().flex_col().gap_2().text_sm();
        if let Some((_, host_name)) = target {
            body = body
                .child(locale.text("Target Host", "目标主机"))
                .child(choice(
                    "batch-host",
                    host_name,
                    hosts.iter().map(|(_, name)| name.clone()).collect(),
                    destination.clone(),
                    |draft, i| {
                        draft.host = i;
                        draft.root = 0;
                    },
                ));
        } else {
            body = body.child(locale.text(
                "Connect to a remote Host as an owner first.",
                "请先以所有者身份连接远程主机。",
            ));
        }
        if let Some(root) = root {
            body = body
                .child(locale.text("Trusted folder", "受信任文件夹"))
                .child(choice(
                    "batch-root",
                    &plain_path(root),
                    roots.iter().map(|path| plain_path(path)).collect(),
                    destination.clone(),
                    |draft, i| draft.root = i,
                ));
        } else if let Some(error) = state
            .zip(target)
            .and_then(|(s, (id, _))| s.workspace_git.root_errors.get(id))
        {
            body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
        } else if state
            .zip(target)
            .is_some_and(|(s, (id, _))| !s.workspace_git.roots.contains_key(id))
        {
            body = body.child(locale.text("Reading trusted folders", "正在读取受信任文件夹"));
        } else if target.is_some() {
            body = body.child(locale.text(
                "No trusted folder available. Add one on the target Host.",
                "暂无可用的受信任文件夹，请在目标主机上添加。",
            ));
        }
        if target.is_some() && available.is_empty() {
            body = body.child(locale.text(
                "No projects with a Git remote are missing from this Host.",
                "没有可同步到此主机且具备 Git 远端的项目。",
            ));
        } else if !available.is_empty() {
            let selected_count = available
                .iter()
                .filter(|item| selections.read(cx).contains(&item.project))
                .count();
            let all_selected = selected_count == available.len();
            let toggle_entries = Arc::clone(&available);
            let toggle_selections = selections.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(locale.text(
                        "Select projects to clone from their pushed commits.",
                        "选择要从已推送提交克隆的项目。",
                    ))
                    .child(
                        Button::new("batch-sync-toggle-all")
                            .xsmall()
                            .ghost()
                            .label(if all_selected {
                                locale.text("Deselect all", "取消全选")
                            } else {
                                locale.text("Select all", "全选")
                            })
                            .on_click(move |_, window, cx| {
                                toggle_selections.update(cx, |set, _| {
                                    if all_selected {
                                        for item in toggle_entries.iter() {
                                            set.remove(&item.project);
                                        }
                                    } else {
                                        for item in toggle_entries.iter() {
                                            set.insert(item.project);
                                        }
                                    }
                                });
                                window.refresh();
                            }),
                    ),
            );
            let entries = Arc::clone(&available);
            let selected = selections.clone();
            let branch_choices = branch_selections.clone();
            let list = uniform_list(
                "batch-sync-project-list",
                entries.len(),
                move |range, _, cx| {
                    range
                        .map(|index| {
                            let item = &entries[index];
                            let project = item.project;
                            let checked = selected.read(cx).contains(&project);
                            let selected = selected.clone();
                            let toggle = Checkbox::new(SharedString::from(format!(
                                "batch-sync-project/{project}"
                            )))
                            .checked(checked)
                            .label(item.name.clone())
                            .on_click(move |checked, window, cx| {
                                selected.update(cx, |set, _| {
                                    if *checked {
                                        set.insert(project);
                                    } else {
                                        set.remove(&project);
                                    }
                                });
                                window.refresh();
                            });
                            let controls = div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .child(div().flex_1().min_w_0().overflow_hidden().child(toggle))
                                .when(checked, |row| {
                                    let choices = branch_choices.clone();
                                    row.child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(locale.text("Branch", "分支")),
                                    )
                                    .child(branch_menu(
                                        Button::new(SharedString::from(format!(
                                            "batch-sync-branch/{project}"
                                        )))
                                        .max_w(relative(0.45)),
                                        locale,
                                        item.selected_branch(branch_choices.read(cx)),
                                        item.branches.clone(),
                                        move |value, cx| {
                                            choices.update(cx, |branches, _| {
                                                branches.insert(project, value);
                                            });
                                        },
                                    ))
                                });
                            div()
                                .h(px(48.))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .child(controls)
                                .child(
                                    div()
                                        .pl_5()
                                        .truncate()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(item.url.clone()),
                                )
                        })
                        .collect()
                },
            )
            .h(px((available.len().min(7) * 48) as f32));
            body = body.child(list);
        }
        let actions = target
            .zip(root)
            .map(|((host, _), root)| {
                available
                    .iter()
                    .filter(|p| selections.read(cx).contains(&p.project))
                    .map(|p| GitAction::Clone {
                        workspace,
                        project: p.project,
                        host: host.clone(),
                        root: root.clone(),
                        name: p.name.clone(),
                        url: p.url.clone(),
                        branch: p.selected_branch(branch_selections.read(cx)).to_owned(),
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let submit_owner = owner.clone();
        let footer = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("batch-sync-cancel")
                    .label(locale.text("Cancel", "取消"))
                    .on_click(|_, w, c| w.close_dialog(c)),
            )
            .child(
                Button::new("batch-sync-submit")
                    .primary()
                    .disabled(actions.is_empty())
                    .label(locale.text("Clone selected projects", "克隆所选项目"))
                    .on_click(move |_, w, c| {
                        let _ = submit_owner.update(c, |view, c| {
                            for action in &actions {
                                send(view, action.clone(), w, c);
                            }
                        });
                        w.close_dialog(c);
                    }),
            );
        dialog
            .title(locale.text("Sync projects to Host", "批量同步项目到主机"))
            .width(px(500.))
            .child(body)
            .footer(footer)
    });
}

#[cfg(test)]
mod tests {
    use super::{Binding, Edit, HashMap, Source, sources};
    use crate::state::settings_fixtures as fx;
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::WorkspaceStatus;

    fn status(branch: &str, remote: &str) -> WorkspaceStatus {
        WorkspaceStatus {
            branch: branch.into(),
            remote_url: remote.into(),
            head: String::new(),
            upstream: String::new(),
            ahead: 0,
            behind: 0,
            files: Vec::new(),
            worktrees: Vec::new(),
        }
    }

    #[test]
    fn batch_branch_choices_are_independent_and_support_remote_default() {
        let source = |project| Source {
            project,
            name: format!("project-{project}"),
            url: format!("https://example.org/{project}.git"),
            branch: "main".into(),
            branches: vec![String::new(), "main".into(), "release".into()],
        };
        let mut choices = HashMap::from([(1, "release".to_owned()), (2, String::new())]);
        assert_eq!(source(1).selected_branch(&choices), "release");
        assert_eq!(source(2).selected_branch(&choices), "");
        assert_eq!(source(3).selected_branch(&choices), "main");
        choices.insert(1, "stale".into());
        assert_eq!(source(1).selected_branch(&choices), "main");
    }

    #[test]
    fn batch_offers_projects_with_a_remote_and_no_existing_target_location() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        let catalog = &mut state.config.project_workspaces;
        let (next, workspace) = catalog.edited(Edit::Create("Tools".into())).unwrap();
        *catalog = next;
        let workspace = workspace.unwrap();
        let target = fx::remote_host_id();
        for (name, url, already_linked) in [
            ("Ready", "https://example.org/ready.git", false),
            ("Local", "", false),
            ("Shared", "https://example.org/shared.git", true),
        ] {
            let binding = Binding::new(fx::host_id(), name, format!("/projects/{name}"));
            let mut bindings = vec![binding.clone()];
            if name == "Ready" {
                let alternate =
                    Binding::new(fx::host_id(), "ready-release", "/projects/ready-release");
                let other_remote =
                    Binding::new(fx::host_id(), "ready-fork", "/projects/ready-fork");
                for (location, branch, remote) in [
                    (&alternate, "release", url),
                    (&other_remote, "private", "https://example.org/fork.git"),
                ] {
                    state
                        .workspace_git
                        .statuses
                        .insert(location.clone(), status(branch, remote));
                }
                bindings.extend([alternate, other_remote]);
            }
            if already_linked {
                bindings.push(Binding::new(
                    target.clone(),
                    name,
                    format!("/linked/{name}"),
                ));
            }
            let (next, _) = catalog
                .edited(Edit::SaveProject {
                    workspace,
                    project: None,
                    name: name.into(),
                    bindings,
                })
                .unwrap();
            *catalog = next;
            state
                .workspace_git
                .statuses
                .insert(binding, status("main", url));
        }
        let available = sources(&state, workspace, &target);
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].branches, ["", "main", "release"]);
        assert_eq!(available[0].name, "Ready");
        assert_eq!(available[0].url, "https://example.org/ready.git");
    }
}
