//! Per-location Git controls and the two host transfer dialogs.
pub(super) mod batch;
use super::*;
use crate::state::workspace_git::{Action as GitAction, Command};
use gpui_kit::component::popover::Popover;
use meerkat_presentation::paths::plain_path;

fn send(
    view: &mut Conversation,
    action: GitAction,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    view.dispatch(DesktopAction::WorkspaceGit(action), window, cx);
}
fn icon_button(id: String, icon: IconName, label: &'static str) -> Button {
    Button::new(SharedString::from(id))
        .small()
        .ghost()
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
}

pub(super) fn row(
    view: &Conversation,
    workspace: u64,
    project: u64,
    binding: &Binding,
    host_name: &str,
    local_files: bool,
    cx: &mut Context<Conversation>,
) -> Div {
    let locale = view.state.locale();
    let host = HostId::new(binding.key().0).expect("validated binding");
    let online = view.state.workspace_online(&host);
    let status = view.state.workspace_git.statuses.get(binding);
    let owner_access = view.state.workspace_owner(&host);
    let busy = view.state.workspace_git.busy(binding);
    let id = format!(
        "workspace-location/{workspace}/{project}/{:?}",
        binding.key()
    );
    let summary = if !online {
        locale
            .text("Offline · last known status", "离线 · 上次读取的状态")
            .into()
    } else if !owner_access {
        locale
            .text("Requires Host owner access", "需要主机所有者权限")
            .into()
    } else if busy {
        locale.text("Working", "处理中").into()
    } else if let Some(err) = view.state.workspace_git.errors.get(binding) {
        err.clone()
    } else {
        String::new()
    };
    let mut details = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_sm().truncate().child(host_name.to_owned()))
        .child(
            div()
                .text_xs()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(plain_path(binding.path())),
        );
    if let Some(s) = status {
        let change = if s.files.is_empty() {
            locale.text("Clean", "工作区干净").into()
        } else {
            format!("{} {}", s.files.len(), locale.text("changes", "项改动"))
        };
        let detached = s.branch.is_empty();
        let branch = if detached {
            locale.text("HEAD (detached)", "游离 HEAD")
        } else {
            &s.branch
        };
        let head = s.head.chars().take(8).collect::<String>();
        let (is_linked_worktree, linked_worktrees) =
            super::summary::worktree_info(binding.path(), &s.worktrees);
        let mut summary = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .min_w_0()
            .text_xs()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(detached, |d| d.text_color(cx.theme().warning))
                    .child(format!("{branch} @ {head} · {change}")),
            );
        if !s.upstream.is_empty() {
            summary = summary.child("·");
            for (arrow, count, active) in [
                ("↑", s.ahead, cx.theme().success),
                ("↓", s.behind, cx.theme().warning),
            ] {
                let color = if count == 0 {
                    cx.theme().muted_foreground
                } else {
                    active
                };
                summary = summary.child(
                    div()
                        .flex_none()
                        .text_color(color)
                        .child(format!("{arrow}{count}")),
                );
            }
        } else if !detached {
            summary = summary.child(
                div()
                    .flex_none()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text("· No upstream", "· 未关联远端")),
            );
        }
        if is_linked_worktree {
            summary = summary.child(super::summary::badge("Worktree", cx.theme().foreground, cx));
        } else if linked_worktrees > 0 {
            let label = match locale {
                Locale::Chinese => format!("+{linked_worktrees} 个 Worktree"),
                Locale::English => format!(
                    "+{linked_worktrees} {}",
                    if linked_worktrees == 1 {
                        "worktree"
                    } else {
                        "worktrees"
                    }
                ),
            };
            summary = summary.child(super::summary::badge(
                label,
                cx.theme().muted_foreground,
                cx,
            ));
        }
        details = details.child(summary);
    }
    if !summary.is_empty() {
        details = details.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(summary),
        );
    }
    let mut tools = div().flex().flex_none().items_center();
    if view.state.project_github_available(&host) {
        let key = (host.clone(), binding.key().1.to_owned());
        tools = tools.child(
            icon_button(format!("{id}/issues"), IconName::CircleDot, "GitHub Issues").on_click(
                cx.listener(move |v, _, w, c| {
                    v.dispatch(super::super::projects::github::entry(key.clone()), w, c)
                }),
            ),
        );
    }
    if local_files {
        let h = host.clone();
        let p = binding.key().1.to_owned();
        tools = tools.child(
            icon_button(
                format!("{id}/files"),
                IconName::Folder,
                locale.text("Files and Git", "文件与 Git"),
            )
            .on_click(cx.listener(move |v, _, w, c| {
                v.dispatch(DesktopAction::OpenProjectFiles(h.clone(), p.clone()), w, c)
            })),
        );
    }
    if view.state.hosts.local_id() != Some(&host) {
        let binding = binding.clone();
        tools = tools.child(
            icon_button(
                format!("{id}/files"),
                IconName::Folder,
                locale.text("Files and Git", "文件与 Git"),
            )
            .disabled(!owner_access)
            .on_click(cx.listener(move |v, _, w, c| {
                send(
                    v,
                    GitAction::Browse(crate::state::workspace_git::browser::Browse::Open(
                        workspace,
                        binding.clone(),
                    )),
                    w,
                    c,
                );
            })),
        );
    }
    for (key, icon, label, command, available) in [
        (
            "status",
            IconName::RefreshCw,
            locale.text("Refresh status", "刷新状态"),
            Command::Refresh,
            true,
        ),
        (
            "fetch",
            IconName::Download,
            locale.text("Fetch", "获取更新"),
            Command::Fetch,
            status.is_some_and(|s| !s.remote_url.is_empty()),
        ),
        (
            "pull",
            IconName::ArrowDown,
            locale.text("Fast-forward pull", "快进拉取"),
            Command::Pull,
            status.is_some_and(|s| {
                !s.upstream.is_empty() && s.files.is_empty() && s.behind > 0 && s.ahead == 0
            }),
        ),
        (
            "push",
            IconName::ArrowUp,
            locale.text("Push", "推送"),
            Command::Push,
            status.is_some_and(|s| {
                !s.branch.is_empty()
                    && !s.remote_url.is_empty()
                    && (s.upstream.is_empty() || (s.ahead > 0 && s.behind == 0))
            }),
        ),
        (
            "verify",
            IconName::Play,
            locale.text(
                "Verify working tree (git diff --check)",
                "检查工作区（git diff --check）",
            ),
            Command::Verify,
            status.is_some(),
        ),
    ] {
        let location = binding.clone();
        tools = tools.child(
            icon_button(format!("{id}/{key}"), icon, label)
                .disabled(!owner_access || busy || !available)
                .on_click(cx.listener(move |v, _, w, c| {
                    send(
                        v,
                        GitAction::Command(workspace, location.clone(), command),
                        w,
                        c,
                    )
                })),
        );
    }
    let source = binding.clone();
    tools = tools.child(
        icon_button(
            format!("{id}/copy"),
            IconName::Copy,
            locale.text("Copy Diff to Host", "复制 Diff 到其他主机"),
        )
        .disabled(!owner_access || busy || status.is_none_or(|s| s.files.is_empty()))
        .on_click(cx.listener(move |v, _, w, c| copy_dialog(v, workspace, project, &source, w, c))),
    );
    let owner = cx.weak_entity();
    let location = binding.clone();
    tools = tools.child(
        icon_button(
            format!("{id}/more"),
            IconName::Ellipsis,
            locale.text("More", "更多"),
        )
        .dropdown_menu(move |menu, _, _| {
            let owner = owner.clone();
            let location = location.clone();
            menu.item(
                PopupMenuItem::new(locale.text("Unlink location", "解除关联")).on_click(
                    move |_, w, c| {
                        let owner = owner.clone();
                        let location = location.clone();
                        w.open_alert_dialog(c, move |dialog, _, _| {
                            let owner = owner.clone();
                            let location = location.clone();
                            dialog
                                .confirm()
                                .title(locale.text("Unlink location?", "解除位置关联？"))
                                .child(plain_path(location.path()))
                                .child(
                                    locale.text("Files stay on the Host.", "主机上的文件会保留。"),
                                )
                                .ok_variant(ButtonVariant::Danger)
                                .ok_text(locale.text("Unlink", "解除关联"))
                                .cancel_text(locale.text("Cancel", "取消"))
                                .on_ok(move |_, w, c| {
                                    apply_edit(
                                        &owner,
                                        Edit::Detach {
                                            workspace,
                                            project,
                                            binding: location.clone(),
                                        },
                                        w,
                                        c,
                                    )
                                    .is_ok()
                                })
                        });
                    },
                ),
            )
        }),
    );
    settings::row().child(details).child(tools)
}

pub(super) fn sync_button(
    view: &Conversation,
    workspace: u64,
    project: &Project,
    cx: &mut Context<Conversation>,
) -> Button {
    let locale = view.state.locale();
    let id = project.id();
    Button::new(SharedString::from(format!("workspace-sync/{id}")))
        .small()
        .label(locale.text("Sync to Host", "同步到主机"))
        .on_click(cx.listener(move |v, _, w, c| clone_dialog(v, workspace, id, w, c)))
}

#[derive(Clone, Default)]
struct CloneDraft {
    source: usize,
    host: usize,
    root: usize,
}

fn clone_dialog(
    view: &mut Conversation,
    workspace: u64,
    project: u64,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let locale = view.state.locale();
    let Some(initial) = view
        .state
        .config
        .project_workspaces
        .get(workspace)
        .and_then(|w| w.project(project))
    else {
        return;
    };
    let folder = cx.new(|cx| InputState::new(window, cx).default_value(initial.name().to_owned()));
    let draft = cx.new(|cx: &mut Context<CloneDraft>| {
        cx.subscribe_in(&folder, window, |_, _, event, window, _| {
            if matches!(event, InputEvent::Change) {
                window.refresh();
            }
        })
        .detach();
        CloneDraft {
            source: usize::MAX,
            ..Default::default()
        }
    });
    let branch_selection = cx.new(|_| None::<String>);
    let hosts = view
        .state
        .used_hosts()
        .into_iter()
        .filter_map(|host| {
            let id = host.id?;
            let slot = view.state.hosts.slot(&id)?;
            let eligible = view.state.workspace_online(&id)
                && slot.client.welcome.role == meerkat_protocol::view::DeviceRole::Owner;
            eligible.then_some((id, host.name))
        })
        .collect::<Vec<_>>();
    for (host, _) in &hosts {
        send(view, GitAction::Roots(host.clone()), window, cx);
    }
    let owner = cx.weak_entity();
    window.open_dialog(cx, move |dialog, _, cx| {
        let dialog = dialog
            .title(locale.text("Sync project to Host", "同步项目到主机"))
            .width(px(520.));
        let Some(conversation) = owner.upgrade() else {
            return dialog;
        };
        let state = &conversation.read(cx).state;
        let Some(item) = state
            .config
            .project_workspaces
            .get(workspace)
            .and_then(|w| w.project(project))
        else {
            return dialog.child(locale.text("This project was removed.", "项目已移除。"));
        };
        let current = draft.read(cx);
        let names = host_names(state);
        let bindings = item.bindings();
        let source_index = if current.source == usize::MAX {
            bindings
                .iter()
                .position(|binding| {
                    state
                        .workspace_git
                        .statuses
                        .get(binding)
                        .is_some_and(|status| !status.remote_url.is_empty())
                })
                .unwrap_or(0)
        } else {
            current.source
        };
        let source = bindings.get(source_index);
        let status = source
            .and_then(|binding| state.workspace_git.statuses.get(binding))
            .filter(|status| !status.remote_url.is_empty());
        let mut body = div().flex().flex_col().gap_2().text_sm();
        if let Some(source) = source {
            let label =
                |binding: &Binding| format!("{} · {}", host_label(&names, binding), plain_path(binding.path()));
            body = body
                .child(locale.text("Source location", "源位置"))
                .child(choice(
                    "sync-source",
                    &label(source),
                    bindings.iter().map(label).collect(),
                    draft.clone(),
                    |draft, index| draft.source = index,
                ));
        }
        let mut branch = String::new();
        if let Some(status) = status {
            let branches = clone_branches(state, bindings, &status.remote_url);
            branch = selected_branch(&branches, branch_selection.read(cx).as_ref(), &status.branch).to_owned();
            let selection = branch_selection.clone();
            let menu = branch_menu(Button::new("sync-branch"), locale, &branch, branches, move |value, cx| {
                selection.update(cx, |selected, _| *selected = Some(value));
            });
            body = body
                .child(status.remote_url.clone())
                .child(locale.text("Branch", "分支"))
                .child(menu);
            if !status.files.is_empty() || status.ahead > 0 {
                body = body.child(locale.text(
                    "Only pushed commits will be cloned.",
                    "只会克隆已推送的提交。",
                ));
            }
        } else {
            body = body.child(locale.text(
                "No Git remote available for this location. Check its remote and refresh its status.",
                "此位置暂无可用的 Git 远端，请检查 remote 并刷新状态。",
            ));
        }

        let target = hosts.get(current.host);
        let authorized_target = target.filter(|(id, _)| {
            state.workspace_online(id)
                && state
                    .hosts
                    .slot(id)
                    .is_some_and(|s| s.client.welcome.role == meerkat_protocol::view::DeviceRole::Owner)
        });
        let roots = authorized_target.and_then(|(id, _)| state.workspace_git.roots.get(id));
        let root = roots.and_then(|paths| paths.get(current.root));
        if let Some((_, label)) = target {
            body = body
                .child(locale.text("Target Host", "目标主机"))
                .child(choice(
                    "sync-host",
                    label,
                    hosts.iter().map(|(_, name)| name.clone()).collect(),
                    draft.clone(),
                    |draft, i| {
                        draft.host = i;
                        draft.root = 0;
                    },
                ));
            if authorized_target.is_none() {
                body = body.child(locale.text(
                    "Reconnect to this Host as an owner.",
                    "请以所有者身份重新连接此主机。",
                ));
            } else if let (Some(root), Some(roots)) = (root, roots) {
                body = body
                    .child(locale.text("Trusted folder", "受信任文件夹"))
                    .child(choice(
                        "sync-root",
                        &plain_path(root),
                        roots.iter().map(|path| plain_path(path)).collect(),
                        draft.clone(),
                        |draft, i| draft.root = i,
                    ));
            } else if let Some(error) = target.and_then(|(id, _)| state.workspace_git.root_errors.get(id)) {
                body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
            } else if roots.is_none() {
                body = body.child(locale.text("Reading trusted folders", "正在读取受信任文件夹"));
            } else {
                body = body.child(locale.text("Authorize a folder on the target computer. On Linux, run meerkat-host trust add PATH.", "请在目标电脑授权文件夹。Linux 可运行 meerkat-host trust add PATH。"));
            }
        } else {
            body = body.child(locale.text(
                "Connect to a Host as an owner first.",
                "请先以所有者身份连接主机。",
            ));
        }
        let folder_value = folder.read(cx).value();
        let name = folder_value.trim();
        let valid_name = !name.is_empty()
            && !name.starts_with('.')
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control);
        let mut collision = false;
        if let (Some(root), Some((host, _))) = (root, authorized_target) {
            let separator = if root.contains('\\') { '\\' } else { '/' };
            let path = format!("{}{separator}{name}", root.trim_end_matches(['/', '\\']));
            let equals_path = |existing: &str| {
                if separator == '\\' {
                    existing.replace('/', "\\").eq_ignore_ascii_case(&path)
                } else {
                    existing == path
                }
            };
            collision = state
                .config
                .project_workspaces
                .items()
                .iter()
                .flat_map(Workspace::projects)
                .flat_map(Project::bindings)
                .any(|b| b.key().0 == host.as_str() && equals_path(b.path()));
            let label = locale.text("Destination folder name", "目标文件夹名称");
            body = body
                .child(label)
                .child(Input::new(&folder).id("sync-folder-name").aria_label(label));
            if !valid_name {
                body = body.child(locale.text(
                    "Enter a single folder name.",
                    "请输入单个有效的文件夹名称。",
                ));
            } else if collision {
                body = body.child(locale.text(
                    "This checkout is already linked. Choose another destination.",
                    "该检出位置已关联，请选择其他目标位置。",
                ));
            } else {
                body = body.child(plain_path(&path));
            }
        }
        let action = match (status, authorized_target, root) {
            (Some(source), Some((host, _)), Some(root)) if valid_name && !collision => {
                Some(GitAction::Clone {
                    workspace,
                    project,
                    host: host.clone(),
                    root: root.clone(),
                    name: name.to_owned(),
                    url: source.remote_url.clone(),
                    branch,
                })
            }
            _ => None,
        };
        dialog.child(body).footer(footer(
            "confirm-clone",
            locale.text("Clone", "确认克隆"),
            locale,
            action,
            &owner,
        ))
    });
}

fn clone_branches(state: &State, bindings: &[Binding], remote: &str) -> Vec<String> {
    let mut branches: Vec<_> = bindings
        .iter()
        .filter_map(|binding| state.workspace_git.statuses.get(binding))
        .filter(|status| status.remote_url == remote && !status.branch.is_empty())
        .map(|status| status.branch.clone())
        .collect();
    branches.sort();
    branches.dedup();
    branches.insert(0, String::new());
    branches
}

fn selected_branch<'a>(
    branches: &[String],
    selection: Option<&'a String>,
    fallback: &'a str,
) -> &'a str {
    selection
        .filter(|branch| branches.contains(branch))
        .map(String::as_str)
        .unwrap_or(fallback)
}

fn branch_menu<F: Fn(String, &mut App) + Clone + 'static>(
    button: Button,
    locale: Locale,
    branch: &str,
    branches: Vec<String>,
    select: F,
) -> impl IntoElement + use<F> {
    let label = move |value: &str| {
        if value.is_empty() {
            locale
                .text("Remote default branch", "远端默认分支")
                .to_owned()
        } else {
            value.to_owned()
        }
    };
    let branch = branch.to_owned();
    button
        .small()
        .label(label(&branch))
        .accessibility_label(format!(
            "{} · {}",
            locale.text("Branch", "分支"),
            label(&branch)
        ))
        .icon(IconName::ChevronDown)
        .dropdown_menu(move |menu, _, _| {
            branches.iter().fold(menu.scrollable(true), |menu, value| {
                let select = select.clone();
                let value = value.clone();
                menu.item(
                    PopupMenuItem::new(label(&value))
                        .checked(value == branch)
                        .on_click(move |_, window, cx| {
                            select(value.clone(), cx);
                            window.refresh();
                        }),
                )
            })
        })
}

fn choice(
    id: &'static str,
    label: &str,
    items: Vec<String>,
    draft: Entity<CloneDraft>,
    change: fn(&mut CloneDraft, usize),
) -> impl IntoElement + use<> {
    Button::new(id)
        .small()
        .label(label.to_owned())
        .icon(IconName::ChevronDown)
        .dropdown_menu(move |menu, _, _| {
            items
                .iter()
                .enumerate()
                .fold(menu.scrollable(true), |m, (i, s)| {
                    let draft = draft.clone();
                    m.item(PopupMenuItem::new(s.clone()).on_click(move |_, w, c| {
                        draft.update(c, |v, _| change(v, i));
                        w.refresh();
                    }))
                })
        })
}
fn footer(
    id: &'static str,
    label: impl Into<SharedString>,
    locale: Locale,
    action: Option<GitAction>,
    owner: &WeakEntity<Conversation>,
) -> Div {
    let owner = owner.clone();
    div()
        .flex()
        .justify_end()
        .gap_2()
        .child(
            Button::new("cancel-transfer")
                .label(locale.text("Cancel", "取消"))
                .on_click(|_, w, c| w.close_dialog(c)),
        )
        .child(
            Button::new(id)
                .primary()
                .label(label.into())
                .disabled(action.is_none())
                .on_click(move |_, w, c| {
                    if let Some(a) = action.clone() {
                        let _ = owner.update(c, |v, c| send(v, a, w, c));
                        w.close_dialog(c);
                    }
                }),
        )
}

#[derive(Default)]
struct CopyDraft {
    destinations: HashSet<usize>,
    files: HashSet<usize>,
}
fn copy_dialog(
    view: &Conversation,
    workspace: u64,
    project: u64,
    source: &Binding,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let Some(p) = view
        .state
        .config
        .project_workspaces
        .get(workspace)
        .and_then(|w| w.project(project))
    else {
        return;
    };
    let Some(status) = view.state.workspace_git.statuses.get(source) else {
        return;
    };
    let base = status.head.clone();
    let paths = std::sync::Arc::new(
        status
            .files
            .iter()
            .map(|f| (f.path.clone(), f.status.clone()))
            .collect::<Vec<_>>(),
    );
    let names = host_names(&view.state);
    let source_label = format!(
        "{} · {}",
        host_label(&names, source),
        plain_path(source.path())
    );
    let targets = p
        .bindings()
        .iter()
        .filter(|b| {
            b.key().0 != source.key().0
                && HostId::new(b.key().0).is_ok_and(|id| view.state.workspace_owner(&id))
        })
        .map(|b| (b.clone(), host_label(&names, b).to_owned()))
        .collect::<Vec<_>>();
    let draft = cx.new(|_| CopyDraft {
        destinations: HashSet::new(),
        files: (0..paths.len()).collect(),
    });
    let owner = cx.weak_entity();
    let source = source.clone();
    let locale = view.state.locale();
    window.open_dialog(cx, move |dialog, _, cx| {
        let Some(view) = owner.upgrade() else {
            return dialog;
        };
        let state = &view.read(cx).state;
        let selected = draft.read(cx);
        let chips = targets
            .iter()
            .enumerate()
            .filter(|(i, _)| selected.destinations.contains(i))
            .map(|(_, (binding, host))| {
                let label = if targets
                    .iter()
                    .filter(|(b, _)| b.key().0 == binding.key().0)
                    .count()
                    > 1
                {
                    format!(
                        "{host} · {}",
                        binding
                            .path()
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(binding.path())
                    )
                } else {
                    host.clone()
                };
                div()
                    .flex_none()
                    .text_xs()
                    .rounded_sm()
                    .px_1()
                    .bg(cx.theme().secondary)
                    .child(label)
            });
        let trigger = Button::new("diff-locations")
            .small()
            .w_full()
            .h(px(30.))
            .justify_start()
            .accessibility_label(locale.text("Select destination directories", "选择目标工作目录"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap_1()
                    .overflow_hidden()
                    .when(selected.destinations.is_empty(), |d| {
                        d.child(locale.text("Select destinations", "选择目标工作目录"))
                    })
                    .children(chips),
            )
            .child(Icon::new(IconName::ChevronDown).size_3());
        let options = targets.clone();
        let chooser = draft.clone();
        let picker = Popover::new("diff-location-picker")
            .w(px(400.))
            .trigger(trigger)
            .content(move |_, _, cx| {
                let selected = &chooser.read(cx).destinations;
                div()
                    .id("diff-target-options")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(options.iter().enumerate().map(|(i, (b, h))| {
                        let draft = chooser.clone();
                        Checkbox::new(SharedString::from(format!("diff-target/{i}")))
                            .label(format!("{h} · {}", plain_path(b.path())))
                            .checked(selected.contains(&i))
                            .on_click(move |on, w, c| {
                                draft.update(c, |d, _| {
                                    if *on {
                                        d.destinations.insert(i);
                                    } else {
                                        d.destinations.remove(&i);
                                    }
                                });
                                w.refresh();
                            })
                    }))
            });
        let file_draft = draft.clone();
        let files = paths.clone();
        let list = uniform_list("diff-files", files.len(), move |range, _, cx| {
            range
                .map(|i| {
                    let draft = file_draft.clone();
                    let checked = draft.read(cx).files.contains(&i);
                    div().h_7().child(
                        Checkbox::new(SharedString::from(format!("diff-file/{i}")))
                            .label(format!("{}  {}", files[i].1, files[i].0))
                            .checked(checked)
                            .on_click(move |on, w, c| {
                                draft.update(c, |d, _| {
                                    if *on {
                                        d.files.insert(i);
                                    } else {
                                        d.files.remove(&i);
                                    }
                                });
                                w.refresh();
                            }),
                    )
                })
                .collect()
        })
        .h(px((paths.len().min(8) * 28) as f32));
        let destinations = targets
            .iter()
            .enumerate()
            .filter(|(i, _)| selected.destinations.contains(i))
            .map(|(_, t)| t.0.clone())
            .collect::<Vec<_>>();
        let files = paths
            .iter()
            .enumerate()
            .filter(|(i, _)| selected.files.contains(i))
            .map(|(_, f)| f.0.clone())
            .collect::<Vec<_>>();
        let selected_paths: HashSet<_> = files.iter().map(String::as_str).collect();
        let folded_paths: HashSet<_> = files.iter().map(|p| p.to_lowercase()).collect();
        let problem = destinations.iter().find_map(|binding| {
            let host = HostId::new(binding.key().0).ok()?;
            let windows =
                binding.path().contains('\\') || binding.path().as_bytes().get(1) == Some(&b':');
            let reason = if !state.workspace_online(&host) {
                locale.text("Host disconnected", "主机已断开")
            } else if let Some(error) = state.workspace_git.errors.get(binding) {
                error.as_str()
            } else if let Some(status) = state.workspace_git.statuses.get(binding) {
                if status.head != base {
                    locale.text(
                        "Update to the same base commit first.",
                        "请先更新到相同的基准提交。",
                    )
                } else if status.files.iter().any(|f| {
                    if windows {
                        folded_paths.contains(&f.path.to_lowercase())
                    } else {
                        selected_paths.contains(f.path.as_str())
                    }
                }) {
                    locale.text(
                        "Selected files have changes here.",
                        "此位置已有本地改动，请取消选择冲突文件。",
                    )
                } else {
                    return None;
                }
            } else {
                locale.text(
                    "Refresh this location’s Git status first.",
                    "请先刷新此位置的 Git 状态。",
                )
            };
            Some(format!("{} · {reason}", plain_path(binding.path())))
        });
        let submit_label = match locale {
            Locale::Chinese => format!(
                "复制到 {} 个位置（{} 个文件）",
                destinations.len(),
                files.len()
            ),
            Locale::English => format!(
                "Copy to {} locations ({} files)",
                destinations.len(),
                files.len()
            ),
        };
        let action =
            (!destinations.is_empty() && !files.is_empty() && problem.is_none()).then(|| {
                GitAction::Copy {
                    workspace,
                    source: source.clone(),
                    files,
                    targets: destinations,
                }
            });
        let all_files_selected = !paths.is_empty() && selected.files.len() == paths.len();
        let file_count = paths.len();
        let toggle_files = draft.clone();
        let files_header = div()
            .flex()
            .items_center()
            .justify_between()
            .text_sm()
            .child(div().text_color(cx.theme().muted_foreground).child(format!(
                "{} ({}/{})",
                locale.text("Changed files", "改动文件"),
                selected.files.len(),
                file_count
            )))
            .child(
                Button::new("diff-files-toggle-all")
                    .xsmall()
                    .ghost()
                    .label(if all_files_selected {
                        locale.text("Deselect all", "取消全选")
                    } else {
                        locale.text("Select all", "全选")
                    })
                    .on_click(move |_, window, cx| {
                        toggle_files.update(cx, |d, _| {
                            if all_files_selected {
                                d.files.clear();
                            } else {
                                d.files = (0..file_count).collect();
                            }
                        });
                        window.refresh();
                    }),
            );
        dialog
            .title(locale.text("Copy Diff", "复制 Diff"))
            .width(px(500.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(source_label.clone())
                    .child(picker)
                    .when(targets.is_empty(), |d| {
                        d.child(locale.text(
                            "Link another connected Host location first.",
                            "请先关联另一个已连接的主机位置。",
                        ))
                    })
                    .child(files_header)
                    .child(list)
                    .children(
                        problem
                            .map(|text| div().text_sm().text_color(cx.theme().danger).child(text)),
                    ),
            )
            .footer(footer("confirm-diff", submit_label, locale, action, &owner))
    });
}
