//! Workspace management and the sidebar controls for the saved workspace catalog.
pub(super) mod browser;
mod locations;
mod summary;
use super::{Conversation, DesktopAction, settings, topbar};
use crate::state::{SettingsPage, State};
use gpui_kit::{
    assets::IconName,
    base::{StyledExt, TestSupportExt},
    component::{
        ActiveTheme, Disableable, Icon, Sizable, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenuItem},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat::config::project_workspaces::{Binding, Edit, Problem, Project, Workspace};
use meerkat_presentation::language::Locale;
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::{HostId, ProjectAvailability};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy)]
enum Target {
    Workspace(Option<u64>),
    Project {
        workspace: u64,
        project: Option<u64>,
    },
}

pub(super) fn sidebar_controls(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let refreshing = view.state.hosts.listed().any(|slot| {
        view.state
            .history(&slot.host_id)
            .is_some_and(|h| h.refreshing)
    });
    let refresh = Button::new("refresh-history")
        .xsmall()
        .ghost()
        .icon(IconName::RefreshCw)
        .loading(refreshing)
        .disabled(refreshing)
        .tooltip(locale.text("Refresh", "刷新"))
        .accessibility_label(locale.text("Refresh", "刷新"))
        .on_click(cx.listener(|view, _, window, cx| {
            view.dispatch(DesktopAction::RefreshHistory, window, cx)
        }));
    let row = div().flex().items_center().gap_1().px_3().pb_1p5();
    let Some(workspace) = view.state.active_project_workspace() else {
        return row
            .child(
                div().flex_1().min_w_0().child(
                    edit_button(
                        "create-workspace",
                        locale.text("New workspace", "新建工作区"),
                        Target::Workspace(None),
                        cx,
                    )
                    .icon(IconName::Plus),
                ),
            )
            .child(refresh);
    };
    let id = workspace.id();
    let entity = cx.weak_entity();
    row.child(div().flex_1().min_w_0().child(picker(view, cx)))
        .child(refresh)
        .child(
            Button::new("workspace-actions")
                .small()
                .ghost()
                .icon(IconName::Ellipsis)
                .accessibility_label(locale.text("Workspace actions", "工作区操作"))
                .dropdown_menu(move |menu, window, cx| {
                    topbar::hold_sidebar_menu(&entity, window, cx);
                    menu.item(edit_item(
                        locale.text("Add project", "添加项目"),
                        Target::Project {
                            workspace: id,
                            project: None,
                        },
                        &entity,
                    ))
                    .item(edit_item(
                        locale.text("Rename workspace", "重命名工作区"),
                        Target::Workspace(Some(id)),
                        &entity,
                    ))
                    .item(edit_item(
                        locale.text("New workspace", "新建工作区"),
                        Target::Workspace(None),
                        &entity,
                    ))
                    .separator()
                    .item(
                        PopupMenuItem::new(locale.text("Manage workspaces", "管理工作区"))
                            .on_click({
                                let entity = entity.clone();
                                move |_, window, cx| {
                                    let _ = entity.update(cx, |view, cx| {
                                        view.dispatch(
                                            DesktopAction::OpenSettingsPage(
                                                SettingsPage::Workspace(id),
                                            ),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            }),
                    )
                }),
        )
}

fn edit_item(
    label: &'static str,
    target: Target,
    entity: &WeakEntity<Conversation>,
) -> PopupMenuItem {
    let entity = entity.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = entity.update(cx, |view, cx| open_editor(view, target, window, cx));
    })
}

fn picker(view: &Conversation, cx: &mut Context<Conversation>) -> impl IntoElement {
    let locale = view.state.locale();
    let active = view.state.active_project_workspace();
    let selected = active.map(Workspace::id);
    let label = active
        .map_or_else(
            || locale.text("No workspaces", "暂无工作区"),
            Workspace::name,
        )
        .to_owned();
    let choices: Vec<_> = view
        .state
        .config
        .project_workspaces
        .items()
        .iter()
        .map(|workspace| (workspace.id(), workspace.name().to_owned()))
        .collect();
    let entity = cx.weak_entity();
    Button::new("sidebar-workspace-picker")
        .small()
        .ghost()
        .justify_start()
        .min_w_0()
        .w_full()
        .max_w_72()
        .accessibility_label(locale.text("Switch workspace", "切换工作区"))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(Icon::new(IconName::ChevronDown).size_3p5())
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, window, cx| {
            topbar::hold_sidebar_menu(&entity, window, cx);
            choices
                .iter()
                .fold(menu.scrollable(true), |menu, (id, name)| {
                    let id = *id;
                    let entity = entity.clone();
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(selected == Some(id))
                            .on_click(move |_, window, cx| {
                                let _ = entity.update(cx, |view, cx| {
                                    view.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
                                    view.dispatch(DesktopAction::SelectWorkspace(id), window, cx);
                                });
                            }),
                    )
                })
                .separator()
                .item(edit_item(
                    locale.text("New workspace", "新建工作区"),
                    Target::Workspace(None),
                    &entity,
                ))
        })
}

fn project_count(workspace: &Workspace, locale: Locale) -> String {
    let count = workspace.projects().len();
    format!(
        "{count} {}",
        locale.text(if count == 1 { "project" } else { "projects" }, "个项目")
    )
}

fn workspace_summary(workspace: &Workspace, locale: Locale) -> String {
    let projects = project_count(workspace, locale);
    let locations: usize = workspace
        .projects()
        .iter()
        .map(|project| project.bindings().len())
        .sum();
    if locations == 0 {
        projects
    } else {
        format!(
            "{projects} · {locations} {}",
            locale.text(
                if locations == 1 {
                    "location"
                } else {
                    "locations"
                },
                "个位置"
            )
        )
    }
}

pub(super) fn render_list(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let items = view.state.config.project_workspaces.items();
    let reorderable = items.len() > 1;
    let mut rows = Vec::with_capacity(items.len());
    for (index, workspace) in items.iter().enumerate() {
        let id = workspace.id();
        let name = workspace.name().to_owned();
        let summary = workspace_summary(workspace, locale);
        let prev_id = index.checked_sub(1).map(|i| items[i].id());
        let next_id = items.get(index + 1).map(Workspace::id);
        let mut row = div().flex().items_center().gap_1().pr_2().child(
            div().flex_1().min_w_0().child(
                Button::new(SharedString::from(format!("workspace-details/{id}")))
                    .ghost()
                    .w_full()
                    .h(px(48.))
                    .accessibility_label(name.clone())
                    .child(super::history::workspace_icon().size_4())
                    .child(div().flex_1().min_w_0().text_left().truncate().child(name))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    )
                    .child(Icon::new(IconName::ChevronRight).size_4())
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dispatch(
                            DesktopAction::OpenSettingsPage(SettingsPage::Workspace(id)),
                            window,
                            cx,
                        )
                    })),
            ),
        );
        if reorderable {
            let move_up_label = locale.text("Move workspace up", "上移工作区");
            let move_down_label = locale.text("Move workspace down", "下移工作区");
            row = row
                .child(
                    Button::new(SharedString::from(format!("workspace-move-up/{id}")))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowUp)
                        .disabled(prev_id.is_none())
                        .tooltip(move_up_label)
                        .accessibility_label(move_up_label)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if let Some(target) = prev_id {
                                view.dispatch(
                                    DesktopAction::EditProjectWorkspace(Edit::MoveWorkspace {
                                        source: id,
                                        target,
                                        after: false,
                                    }),
                                    window,
                                    cx,
                                );
                            }
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("workspace-move-down/{id}")))
                        .xsmall()
                        .ghost()
                        .icon(IconName::ArrowDown)
                        .disabled(next_id.is_none())
                        .tooltip(move_down_label)
                        .accessibility_label(move_down_label)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            if let Some(target) = next_id {
                                view.dispatch(
                                    DesktopAction::EditProjectWorkspace(Edit::MoveWorkspace {
                                        source: id,
                                        target,
                                        after: true,
                                    }),
                                    window,
                                    cx,
                                );
                            }
                        })),
                );
        }
        rows.push(row);
    }
    if items.is_empty() {
        rows.push(settings::row().child(locale.text(
            "Create a workspace to group related projects.",
            "创建工作区，把一起使用的项目放在同一处。",
        )));
    }
    div()
        .flex()
        .flex_col()
        .gap_6()
        .child(
            settings::row()
                .child(format!(
                    "{} {}",
                    items.len(),
                    locale.text(
                        if items.len() == 1 {
                            "workspace"
                        } else {
                            "workspaces"
                        },
                        "个工作区"
                    )
                ))
                .child(
                    edit_button(
                        "create-workspace",
                        locale.text("New workspace", "新建工作区"),
                        Target::Workspace(None),
                        cx,
                    )
                    .primary()
                    .icon(IconName::Plus),
                ),
        )
        .child(settings::section(
            locale.text("All workspaces", "全部工作区"),
            rows,
            cx,
        ))
}

pub(super) fn render_settings(view: &Conversation, id: u64, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let workspace = view
        .state
        .config
        .project_workspaces
        .get(id)
        .expect("resolved workspace page");
    let has_online_locations =
        workspace
            .projects()
            .iter()
            .flat_map(Project::bindings)
            .any(|binding| {
                HostId::new(binding.key().0).is_ok_and(|host| view.state.workspace_owner(&host))
            });
    let has_fetchable_locations =
        workspace
            .projects()
            .iter()
            .flat_map(Project::bindings)
            .any(|binding| {
                view.state
                    .workspace_git
                    .statuses
                    .get(binding)
                    .is_some_and(|s| !s.remote_url.is_empty())
                    && HostId::new(binding.key().0)
                        .is_ok_and(|host| view.state.workspace_owner(&host))
            });
    let mut page = div()
        .flex()
        .flex_col()
        .gap_6()
        .child(
            settings::row()
                .child(
                    Button::new("all-workspaces")
                        .small()
                        .ghost()
                        .icon(IconName::ChevronLeft)
                        .label(locale.text("All workspaces", "全部工作区"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(
                                DesktopAction::OpenSettingsPage(SettingsPage::Workspaces),
                                window,
                                cx,
                            )
                        })),
                )
                .child(edit_button(
                    "rename-workspace",
                    locale.text("Rename workspace", "重命名工作区"),
                    Target::Workspace(Some(id)),
                    cx,
                )),
        )
        .child(settings::section(
            locale.text("Projects", "项目"),
            {
                let mut rows = vec![
                    settings::row()
                        .child(if workspace.projects().is_empty() {
                            locale
                                .text(
                                    "Add your first project and link its Host directories.",
                                    "添加第一个项目，关联它在各主机上的目录。",
                                )
                                .to_owned()
                        } else {
                            workspace_summary(workspace, locale)
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .when(!workspace.projects().is_empty(), |bar| {
                                    bar.child(
                                        Button::new("workspace-refresh-all")
                                            .small()
                                            .ghost()
                                            .icon(IconName::RefreshCw)
                                            .disabled(!has_online_locations)
                                            .tooltip(locale.text(
                                                "Refresh all locations",
                                                "刷新全部位置状态",
                                            ))
                                            .accessibility_label(locale.text(
                                                "Refresh all locations",
                                                "刷新全部位置状态",
                                            ))
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.dispatch(
                                                    DesktopAction::WorkspaceGit(
                                                        crate::state::workspace_git::Action::RefreshAll(
                                                            id,
                                                        ),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("workspace-fetch-all")
                                            .small()
                                            .ghost()
                                            .icon(IconName::Download)
                                            .disabled(!has_fetchable_locations)
                                            .tooltip(locale.text(
                                                "Fetch all locations",
                                                "全部获取更新",
                                            ))
                                            .accessibility_label(locale.text(
                                                "Fetch all locations",
                                                "全部获取更新",
                                            ))
                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                view.dispatch(
                                                    DesktopAction::WorkspaceGit(
                                                        crate::state::workspace_git::Action::FetchAll(
                                                            id,
                                                        ),
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                })
                                .child(locations::batch::button(view, id, cx))
                                .child(
                                    edit_button(
                                        "add-workspace-project",
                                        locale.text("Add project", "添加项目"),
                                        Target::Project {
                                            workspace: id,
                                            project: None,
                                        },
                                        cx,
                                    )
                                    .primary(),
                                ),
                        ),
                ];
                if let Some(overview) = summary::overview_row(&view.state, workspace, locale, cx) {
                    rows.push(overview);
                }
                rows
            },
            cx,
        ));

    let host_names = host_names(&view.state);
    let local_projects: HashSet<_> = view
        .state
        .local_file_projects()
        .map(|(host, project)| (host.as_str(), project.id.as_str()))
        .collect();
    for project in workspace.projects() {
        let project_id = project.id();
        let name = project.name().to_owned();
        let mut rows = vec![
            settings::row()
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if project.bindings().is_empty() {
                            locale.text("No Host directories linked", "尚未关联 Host 目录")
                        } else {
                            locale.text("Locations", "项目位置")
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(edit_button(
                            SharedString::from(format!("edit-workspace-project/{project_id}")),
                            locale.text("Link existing location", "关联已有位置"),
                            Target::Project {
                                workspace: id,
                                project: Some(project_id),
                            },
                            cx,
                        ))
                        .child(locations::sync_button(view, id, project, cx))
                        .child(remove_button(
                            format!("remove-workspace-project/{project_id}").into(),
                            Edit::RemoveProject {
                                workspace: id,
                                project: project_id,
                            },
                            name.clone(),
                            locale,
                            cx,
                        )),
                ),
        ];
        rows.extend(project.bindings().iter().map(|binding| {
            let host = host_label(&host_names, binding);
            locations::row(
                view,
                id,
                project_id,
                binding,
                host,
                local_projects.contains(&binding.key()),
                cx,
            )
        }));
        page = page.child(settings::section_with_heading(
            project_heading(view, id, project, cx),
            rows,
            cx,
        ));
    }
    if let Some(entries) = view
        .state
        .workspace_git
        .log
        .get(&id)
        .filter(|entries| !entries.is_empty())
    {
        let owner = cx.weak_entity();
        let count = entries.len();
        let activity = uniform_list("workspace-git-activity", count, move |range, _, cx| {
            let Some(view) = owner.upgrade() else {
                return Vec::new();
            };
            let Some(log) = view.read(cx).state.workspace_git.log.get(&id) else {
                return Vec::new();
            };
            range
                .filter_map(|index| Some((index, log.get(index)?.clone())))
                .map(|(index, entry)| {
                    let text = entry.text;
                    div()
                        .id(("workspace-activity", index))
                        .h_7()
                        .px_3()
                        .text_sm()
                        .truncate()
                        .when(entry.is_error, |row| row.text_color(cx.theme().danger))
                        .child(text.clone())
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(text.clone())
                                .build(window, cx)
                        })
                })
                .collect()
        })
        .h(px((count.min(8) * 28) as f32));
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .px_1()
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child(locale.text("Workspace activity", "工作区操作记录")),
            )
            .child(
                Button::new("clear-workspace-activity")
                    .xsmall()
                    .ghost()
                    .label(locale.text("Clear", "清空"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dispatch(
                            DesktopAction::WorkspaceGit(
                                crate::state::workspace_git::Action::ClearLog(id),
                            ),
                            window,
                            cx,
                        );
                    })),
            );
        page = page.child(settings::section_with_heading(
            heading,
            vec![div().child(activity)],
            cx,
        ));
    }
    page.child(settings::section(
        locale.text("Management", "管理"),
        vec![
            settings::row()
                .child(locale.text("Remove workspace", "移除工作区"))
                .child(remove_button(
                    "remove-workspace".into(),
                    Edit::Remove(id),
                    workspace.name().to_owned(),
                    locale,
                    cx,
                )),
        ],
        cx,
    ))
}

pub(super) struct InlineRename {
    workspace: u64,
    project: u64,
    input: Entity<InputState>,
    error: Option<String>,
    _enter: Subscription,
}

impl InlineRename {
    pub(super) fn applies(&self, state: &State) -> bool {
        state.settings_open
            && state.settings_page() == SettingsPage::Workspace(self.workspace)
            && state
                .config
                .project_workspaces
                .get(self.workspace)
                .and_then(|workspace| workspace.project(self.project))
                .is_some()
    }
}

fn project_heading(
    view: &Conversation,
    workspace: u64,
    project: &Project,
    cx: &mut Context<Conversation>,
) -> Div {
    let locale = view.state.locale();
    let id = project.id();
    let heading = div().px_1().text_sm().font_semibold();
    if let Some(rename) = view
        .settings_controls
        .project_rename
        .as_ref()
        .filter(|rename| rename.workspace == workspace && rename.project == id)
    {
        return heading
            .flex()
            .flex_col()
            .gap_1()
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    view.settings_controls.project_rename = None;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&rename.input)
                                .id("workspace-project-rename-input")
                                .small()
                                .aria_label(locale.text("Project name", "项目名称")),
                        ),
                    )
                    .child(
                        Button::new("save-workspace-project-name")
                            .small()
                            .primary()
                            .label(locale.text("Save", "保存"))
                            .tooltip_with_action(
                                locale.text("Save", "保存"),
                                &gpui_kit::base::input::Enter {
                                    secondary: false,
                                    shift: false,
                                },
                                Some("Input"),
                            )
                            .on_click(cx.listener(|view, _, window, cx| {
                                save_project_name(view, window, cx);
                            })),
                    )
                    .child(
                        Button::new("cancel-workspace-project-rename")
                            .small()
                            .ghost()
                            .label(locale.text("Cancel", "取消"))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.settings_controls.project_rename = None;
                                cx.notify();
                            })),
                    ),
            )
            .children(
                rename
                    .error
                    .as_ref()
                    .map(|error| div().text_color(cx.theme().danger).child(error.clone())),
            );
    }
    let name = project.name().to_owned();
    let label = locale.text("Rename project", "重命名项目");
    let alignment = summary::project_alignment_badge(&view.state, project, locale, cx);
    heading
        .flex()
        .items_center()
        .gap_2()
        .child(div().min_w_0().truncate().child(name.clone()))
        .children(alignment)
        .child(
            Button::new(SharedString::from(format!("rename-workspace-project/{id}")))
                .xsmall()
                .ghost()
                .icon(IconName::Pencil)
                .accessibility_label(label)
                .tooltip(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    let input =
                        cx.new(|cx| InputState::new(window, cx).default_value(name.clone()));
                    let enter = cx.subscribe_in(&input, window, |view, _, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            save_project_name(view, window, cx);
                        }
                    });
                    view.settings_controls.project_rename = Some(InlineRename {
                        workspace,
                        project: id,
                        input: input.clone(),
                        error: None,
                        _enter: enter,
                    });
                    cx.notify();
                    window.defer(cx, move |window, cx| {
                        input.update(cx, |input, cx| {
                            input.focus(window, cx);
                            input.select_all(window, cx);
                        });
                    });
                })),
        )
}

fn save_project_name(view: &mut Conversation, window: &mut Window, cx: &mut Context<Conversation>) {
    let Some(rename) = view.settings_controls.project_rename.as_ref() else {
        return;
    };
    let edit = Edit::RenameProject {
        workspace: rename.workspace,
        project: rename.project,
        name: rename.input.read(cx).value().to_string(),
    };
    view.dispatch(DesktopAction::EditProjectWorkspace(edit), window, cx);
    if let Some(error) = view.state.project_workspace_error.clone() {
        if let Some(rename) = &mut view.settings_controls.project_rename {
            rename.error = Some(error);
        }
    } else {
        view.settings_controls.project_rename = None;
    }
    cx.notify();
}

fn edit_button(
    id: impl Into<ElementId>,
    label: &'static str,
    target: Target,
    cx: &mut Context<Conversation>,
) -> Button {
    Button::new(id)
        .small()
        .label(label)
        .on_click(cx.listener(move |view, _, window, cx| {
            open_editor(view, target, window, cx);
        }))
}

fn remove_button(
    id: SharedString,
    edit: Edit,
    name: String,
    locale: Locale,
    cx: &mut Context<Conversation>,
) -> Button {
    let entity = cx.weak_entity();
    Button::new(id)
        .small()
        .danger()
        .label(locale.text("Remove", "移除"))
        .on_click(move |_, window, cx| {
            let entity = entity.clone();
            let edit = edit.clone();
            let name = name.clone();
            let problem = cx.new(|_| None::<String>);
            window.open_alert_dialog(cx, move |dialog, _, cx| {
                let problem = problem.clone();
                let edit = edit.clone();
                let entity = entity.clone();
                let title = match edit {
                    Edit::Remove(_) => locale.text("Remove workspace?", "移除工作区？"),
                    _ => locale.text("Remove project from workspace?", "从工作区移除项目？"),
                };
                dialog
                    .confirm()
                    .ok_variant(ButtonVariant::Danger)
                    .ok_text(locale.text("Remove", "移除"))
                    .cancel_text(locale.text("Cancel", "取消"))
                    .title(title)
                    .child(name.clone())
                    .child(locale.text(
                        "The linked directories and their threads stay on their Hosts.",
                        "关联的目录和会话仍保留在各自的 Host 上。",
                    ))
                    .children(error_message(&problem, cx))
                    .on_ok(move |_, window, cx| {
                        let result = apply_edit(&entity, edit.clone(), window, cx);
                        show_edit_result(&problem, result, window, cx)
                    })
            });
        })
}

struct Choice {
    name: String,
    label: String,
    binding: Binding,
    search_text: String,
}

impl Choice {
    fn new(name: String, label: String, binding: Binding) -> Self {
        let search_text = format!("{label}\n{}", plain_path(binding.path())).to_lowercase();
        Self {
            label,
            binding,
            search_text,
            name,
        }
    }
}

struct Editor {
    choices: Vec<Choice>,
    selected: HashSet<usize>,
    matching: Vec<usize>,
    scroll: UniformListScrollHandle,
}

impl Editor {
    fn filter(&mut self, query: &str) {
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        self.matching.clear();
        self.matching.extend(
            self.choices
                .iter()
                .enumerate()
                .filter(|(_, choice)| terms.iter().all(|term| choice.search_text.contains(term)))
                .map(|(index, _)| index),
        );
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
    }
}

fn open_editor(
    view: &Conversation,
    target: Target,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let Some(editor) = prepare_editor(&view.state, target) else {
        return;
    };
    let owner = cx.weak_entity();
    editor.open(
        view.state.locale(),
        move |edit, window, cx| apply_edit(&owner, edit, window, cx),
        window,
        cx,
    );
}

struct EditorDialog {
    target: Target,
    title: &'static str,
    label: &'static str,
    name: String,
    projects: Option<Editor>,
    existing_names: HashSet<String>,
}

fn prepare_editor(state: &State, target: Target) -> Option<EditorDialog> {
    let locale = state.locale();
    let catalog = &state.config.project_workspaces;
    let (title, label, name, editor) = match target {
        Target::Workspace(id) => {
            let workspace = id.and_then(|id| catalog.get(id));
            if id.is_some() && workspace.is_none() {
                return None;
            }
            (
                if id.is_some() {
                    locale.text("Rename workspace", "重命名工作区")
                } else {
                    locale.text("New workspace", "新建工作区")
                },
                locale.text("Workspace name", "工作区名称"),
                workspace.map_or("", Workspace::name),
                None,
            )
        }
        Target::Project { workspace, project } => {
            let workspace = catalog.get(workspace)?;
            let current = project.and_then(|id| workspace.project(id));
            if project.is_some() && current.is_none() {
                return None;
            }
            (
                if project.is_some() {
                    locale.text("Link existing locations", "关联已有位置")
                } else {
                    locale.text("Add project to workspace", "向工作区添加项目")
                },
                locale.text("Project name", "项目名称"),
                current.map_or("", Project::name),
                Some(project_editor(state, workspace)),
            )
        }
    };
    Some(EditorDialog {
        target,
        title,
        label,
        name: name.to_owned(),
        projects: editor,
        existing_names: match target {
            Target::Workspace(current_id) => catalog
                .items()
                .iter()
                .filter(|w| Some(w.id()) != current_id)
                .map(|w| w.name().to_lowercase())
                .collect(),
            Target::Project { .. } => HashSet::new(),
        },
    })
}

impl EditorDialog {
    fn open(
        self,
        locale: Locale,
        apply: impl Fn(Edit, &mut Window, &mut App) -> Result<(), String> + Clone + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Self {
            target,
            title,
            label,
            name,
            projects,
            existing_names,
        } = self;
        let editor = projects.map(|projects| {
            let search = cx.new(|cx| {
                InputState::new(window, cx).placeholder(
                    locale.text("Search projects, Hosts, or paths", "搜索项目、Host 或路径"),
                )
            });
            let editor = cx.new(|cx: &mut Context<Editor>| {
                cx.subscribe_in(&search, window, |editor, input, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.filter(input.read(cx).value().as_ref());
                        cx.notify();
                        window.refresh();
                    }
                })
                .detach();
                projects
            });
            (editor, search)
        });
        let creating = matches!(target, Target::Workspace(None));
        let editing_workspace = matches!(target, Target::Workspace(_));
        let linking = matches!(
            target,
            Target::Project {
                project: Some(_),
                ..
            }
        );
        let adding = matches!(target, Target::Project { .. });
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        let focus = if adding {
            editor.as_ref().expect("project picker").1.clone()
        } else {
            input.clone()
        };
        let problem = cx.new(|cx| {
            if editing_workspace {
                cx.subscribe_in(&input, window, |_, _, event, window, _| {
                    if matches!(event, InputEvent::Change) {
                        window.refresh();
                    }
                })
                .detach();
            }
            None::<String>
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let value = input.read(cx).value();
            let trimmed = value.trim();
            let duplicate = editing_workspace && existing_names.contains(&trimmed.to_lowercase());
            let name_problem = if duplicate {
                Some(Problem::DuplicateWorkspace)
            } else if trimmed.chars().count() > 120 || trimmed.contains(['\r', '\n']) {
                Some(Problem::Name)
            } else {
                None
            };
            let selected_count = editor
                .as_ref()
                .map_or(0, |(editor, _)| editor.read(cx).selected.len());
            let invalid = (editing_workspace && (trimmed.is_empty() || name_problem.is_some()))
                || (adding && selected_count == 0);
            let submit = {
                let editor = editor.clone();
                let input = input.clone();
                let apply = apply.clone();
                let problem = problem.clone();
                move |window: &mut Window, cx: &mut App| {
                    if invalid {
                        return false;
                    }
                    let name = input.read(cx).value().to_string();
                    let edit = match target {
                        Target::Workspace(None) => Edit::Create(name),
                        Target::Workspace(Some(id)) => Edit::Rename(id, name),
                        Target::Project {
                            workspace,
                            project: None,
                        } => {
                            let picker = editor.as_ref().expect("project picker").0.read(cx);
                            let projects = picker
                                .choices
                                .iter()
                                .enumerate()
                                .filter(|(index, _)| picker.selected.contains(index))
                                .map(|(_, choice)| (choice.name.clone(), choice.binding.clone()))
                                .collect();
                            Edit::LinkProjects {
                                workspace,
                                projects,
                            }
                        }
                        Target::Project {
                            workspace,
                            project: Some(project),
                        } => {
                            let picker = editor.as_ref().expect("location picker").0.read(cx);
                            let bindings = picker
                                .choices
                                .iter()
                                .enumerate()
                                .filter(|(index, _)| picker.selected.contains(index))
                                .map(|(_, choice)| choice.binding.clone())
                                .collect();
                            Edit::Attach {
                                workspace,
                                project,
                                bindings,
                            }
                        }
                    };
                    let result = apply(edit, window, cx);
                    show_edit_result(&problem, result, window, cx)
                }
            };
            let enter = submit.clone();
            let name_field = || {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    // The dialog body clips the last field's outward focus ring.
                    .when(!creating, |field| field.pb(px(3.)))
                    .child(label)
                    .child(
                        Input::new(&input)
                            .id("workspace-editor-name")
                            .aria_label(label),
                    )
            };
            dialog
                .title(title)
                .width(px(480.))
                .on_ok(move |_, window, cx| enter(window, cx))
                .children((!adding).then(&name_field))
                .children(
                    editor.as_ref().map(|(editor, search)| {
                        binding_picker(editor, search, !linking, locale, cx)
                    }),
                )
                .when(creating || name_problem.is_some(), |dialog| {
                    dialog.child(
                        div()
                            .text_sm()
                            .text_color(if name_problem.is_some() {
                                cx.theme().danger
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(if let Some(problem) = name_problem {
                                problem.text(locale)
                            } else {
                                locale.text(
                                    "Add projects and link Host directories after creation.",
                                    "创建后可添加项目，并关联主机目录。",
                                )
                            }),
                    )
                })
                .children(error_message(&problem, cx))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            super::dialog_button(
                                "cancel-workspace-edit",
                                locale.text("Cancel", "取消"),
                                &gpui_kit::base::actions::Cancel,
                            )
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            super::dialog_button(
                                "save-workspace-edit",
                                if creating {
                                    locale.text("Create workspace", "创建工作区").to_owned()
                                } else if linking {
                                    format!("{} ({selected_count})", locale.text("Link", "关联"))
                                } else if adding {
                                    format!("{} ({selected_count})", locale.text("Add", "添加"))
                                } else {
                                    locale.text("Save", "保存").to_owned()
                                },
                                &gpui_kit::base::actions::Confirm { secondary: false },
                            )
                            .primary()
                            .disabled(invalid)
                            .on_click(move |_, window, cx| {
                                if submit(window, cx) {
                                    window.close_dialog(cx);
                                }
                            }),
                        ),
                )
        });
        window.defer(cx, move |window, cx| {
            focus.update(cx, |input, cx| input.focus(window, cx));
        });
    }
}

fn project_editor(state: &State, workspace: &Workspace) -> Editor {
    let claimed: HashSet<_> = workspace
        .projects()
        .iter()
        .flat_map(Project::bindings)
        .map(Binding::key)
        .collect();
    let choices: Vec<_> = state
        .used_hosts()
        .into_iter()
        .filter_map(|host| Some((host.id?, host.name)))
        .flat_map(|(host, label)| {
            state
                .listed_projects(&host)
                .iter()
                .filter(|project| !claimed.contains(&(host.as_str(), project.id.as_str())))
                .map(|project| {
                    Choice::new(
                        project.name.clone(),
                        format!("{label} · {}", project.name),
                        Binding::new(host.clone(), project.id.clone(), project.path.clone()),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let selected = HashSet::new();
    Editor {
        matching: (0..choices.len()).collect(),
        choices,
        selected,
        scroll: UniformListScrollHandle::new(),
    }
}

fn binding_picker(
    editor: &Entity<Editor>,
    search: &Entity<InputState>,
    adding: bool,
    locale: Locale,
    cx: &App,
) -> Div {
    let draft = editor.read(cx);
    let container = div().flex().flex_col().gap_2().text_sm().child(if adding {
        locale.text("Select projects", "选择已有项目")
    } else {
        locale.text("Link Host directories", "关联 Host 目录")
    });
    if draft.choices.is_empty() {
        return container.child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "Add a directory in the Projects sidebar to link it here.",
                    "在「项目」侧栏添加目录后，即可在这里关联。",
                )),
        );
    }
    let container = container.child(
        Input::new(search)
            .id("workspace-binding-search")
            .small()
            .cleanable(true)
            .prefix(Icon::new(IconName::Search).size_4()),
    );
    let count = draft.matching.len();
    if count == 0 {
        return container.child(
            div()
                .id("workspace-binding-no-matches")
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text("No matching directories.", "没有匹配的目录。")),
        );
    }
    let scroll = draft.scroll.clone();
    let editor = editor.clone();
    container.child(
        uniform_list(
            "workspace-binding-candidates",
            count,
            move |range, _, cx| {
                let draft = editor.read(cx);
                range
                    .map(|row| {
                        let index = draft.matching[row];
                        let choice = &draft.choices[index];
                        let key = choice.binding.key();
                        let id = SharedString::from(format!("workspace-binding/{:?}", key));
                        let editor = editor.clone();
                        div()
                            .h_12()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .px_1()
                            .child(
                                Checkbox::new(id)
                                    .label(choice.label.clone())
                                    .checked(draft.selected.contains(&index))
                                    .on_click(move |checked, window, cx| {
                                        editor.update(cx, |draft, cx| {
                                            if *checked {
                                                draft.selected.insert(index);
                                            } else {
                                                draft.selected.remove(&index);
                                            }
                                            cx.notify();
                                        });
                                        window.refresh();
                                    }),
                            )
                            .child(
                                div()
                                    .pl_5()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(plain_path(choice.binding.path())),
                            )
                    })
                    .collect()
            },
        )
        .h(px((count.min(5) * 48) as f32))
        .track_scroll(&scroll),
    )
}

fn host_names(state: &State) -> HashMap<String, String> {
    state
        .used_hosts()
        .into_iter()
        .filter_map(|host| Some((host.known_id()?.as_str().to_owned(), host.name)))
        .collect()
}

fn host_label<'a>(names: &'a HashMap<String, String>, binding: &'a Binding) -> &'a str {
    let (host, _) = binding.key();
    names.get(host).map_or(host, String::as_str)
}

fn error_message(problem: &Entity<Option<String>>, cx: &App) -> Option<Div> {
    let error = problem.read(cx).as_ref()?;
    Some(
        div()
            .text_sm()
            .text_color(cx.theme().danger)
            .child(error.clone()),
    )
}

fn apply_edit(
    owner: &WeakEntity<Conversation>,
    edit: Edit,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    owner
        .update(cx, |view, cx| {
            view.dispatch(DesktopAction::EditProjectWorkspace(edit), window, cx);
            if let Some(error) = &view.state.project_workspace_error {
                return Err(error.clone());
            }
            view.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
            Ok(())
        })
        .map_err(|error| error.to_string())?
}

fn show_edit_result(
    problem: &Entity<Option<String>>,
    result: Result<(), String>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let saved = result.is_ok();
    problem.update(cx, |problem, _| *problem = result.err());
    window.refresh();
    saved
}

#[derive(Clone)]
pub(super) struct HostRow {
    project: u64,
    binding: Binding,
    name: SharedString,
    grouped: bool,
    available: bool,
}

impl HostRow {
    pub(super) fn new(
        project: u64,
        binding: Binding,
        name: SharedString,
        grouped: bool,
        available: bool,
    ) -> Self {
        Self {
            project,
            binding,
            name,
            grouped,
            available,
        }
    }

    pub(super) fn render(
        &self,
        row: Div,
        owner: &WeakEntity<Conversation>,
        local_host: Option<&HostId>,
        locale: Locale,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let key = self.binding.key();
        let id = SharedString::from(format!("workspace-host/{}/{key:?}", self.project));
        let (icon, label) = if self.grouped {
            let dir = self
                .binding
                .path()
                .rsplit(['/', '\\'])
                .find(|part| !part.is_empty())
                .unwrap_or(self.binding.path());
            (IconName::Folder, dir.to_owned())
        } else {
            (IconName::Laptop, self.name.to_string())
        };
        let grouped = self.grouped;
        let project = self.project;
        let toggle_owner = owner.clone();
        let binding = self.binding.clone();
        let title =
            super::history::hover_title(format!("{id}/title").into(), label.into(), window, cx)
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    let _ = toggle_owner.update(cx, |view, cx| {
                        if !view.state.session_query.trim().is_empty() {
                            return;
                        }
                        if !grouped {
                            view.dispatch(
                                DesktopAction::ToggleWorkspaceHost(
                                    project,
                                    binding.key().0.to_owned(),
                                ),
                                window,
                                cx,
                            );
                            return;
                        }
                        let Ok(host) = HostId::new(binding.key().0) else {
                            return;
                        };
                        let key = (host, Some(binding.key().1.to_owned()));
                        super::history::toggle_projects(view, vec![key], cx);
                    });
                });
        let mut row = row
            .w_full()
            .id(id)
            .when(self.grouped, |row| row.pl_9())
            .when(!self.grouped, |row| row.pl_6())
            .pr_2()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(icon).size_3p5())
            .child(title);
        if let Ok(host) = HostId::new(key.0) {
            let more_owner = owner.clone();
            let more_key = (host.clone(), key.1.to_owned());
            let more = locale.text("More…", "更多…");
            row = row.child(
                Button::new("workspace-project-more")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip(more)
                    .accessibility_label(more)
                    .on_click(move |_, window, cx| {
                        let _ = more_owner.update(cx, |view, cx| {
                            view.dispatch(
                                super::projects::github::more(more_key.clone()),
                                window,
                                cx,
                            )
                        });
                    }),
            );
            if self.available {
                let local = local_host == Some(&host);
                let binding = self.binding.clone();
                let can_browse = local
                    || owner
                        .upgrade()
                        .is_some_and(|v| v.read(cx).state.workspace_owner(&host));
                let owner = owner.clone();
                let host = host.clone();
                let project = key.1.to_owned();
                let label = locale.text("Browse project files", "浏览项目文件");
                row = row.child(
                    Button::new("browse-workspace-project-files")
                        .disabled(!can_browse)
                        .xsmall()
                        .flex_none()
                        .ghost()
                        .icon(IconName::Folder)
                        .accessibility_label(label)
                        .tooltip(label)
                        .on_click(move |_, window, cx| {
                            let _ = owner.update(cx, |view, cx| {
                                if local {
                                    view.dispatch(
                                        DesktopAction::OpenProjectFiles(
                                            host.clone(),
                                            project.clone(),
                                        ),
                                        window,
                                        cx,
                                    );
                                } else if let Some(workspace) =
                                    view.state.active_project_workspace().map(Workspace::id)
                                {
                                    view.dispatch(
                                        DesktopAction::OpenSettingsPage(SettingsPage::Workspace(
                                            workspace,
                                        )),
                                        window,
                                        cx,
                                    );
                                    view.dispatch(
                                        DesktopAction::WorkspaceGit(
                                            crate::state::workspace_git::Action::Browse(
                                                crate::state::workspace_git::browser::Browse::Open(
                                                    workspace,
                                                    binding.clone(),
                                                ),
                                            ),
                                        ),
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                );
            }
            let label = locale.text("New thread in this directory", "在此目录中开启会话");
            let owner = owner.clone();
            let project = key.1.to_owned();
            row = row.child(
                Button::new("new-workspace-project-thread")
                    .xsmall()
                    .flex_none()
                    .ghost()
                    .icon(IconName::Plus)
                    .disabled(!self.available)
                    .accessibility_label(label)
                    .tooltip(format!("{label}\n{}", plain_path(self.binding.path())))
                    .on_click(move |_, window, cx| {
                        let _ = owner.update(cx, |view, cx| {
                            if view.state.hosts.slot(&host).is_some_and(|slot| {
                                slot.connection_state == meerkat_client::ConnectionState::Connected
                            }) && view.state.listed_projects(&host).iter().any(|item| {
                                item.id == project
                                    && item.availability == ProjectAvailability::Available
                            }) {
                                view.dispatch(
                                    DesktopAction::NewProjectSession(host.clone(), project.clone()),
                                    window,
                                    cx,
                                );
                            }
                        });
                    }),
            );
        }
        row.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Edit, Target, prepare_editor};
    use crate::{
        state::{SettingsPage, State, fixtures, settings_fixtures as fx},
        tray::Action,
    };
    use gpui_kit::{
        AppContext, Context, IntoElement, Render, TestAppContext, Window, div, px, size,
        test::TestWindowExt,
    };
    use meerkat::config::Config;
    use meerkat_presentation::language::Language;
    use meerkat_protocol::view::ClientReplyPayload;

    struct Empty;
    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    fn creates_a_workspace_and_links_a_host_directory_from_dialogs(cx: &mut TestAppContext) {
        let (mut state, _directory) = fx::connected(Language::English, true);
        let mut app = fx::project("/local/app");
        app.name = "Editor".into();
        let mut snapshot = fixtures::snapshot(vec![], vec![fx::project("/other/tool"), app]);
        snapshot.identity = fx::identity();
        fx::deliver(
            &mut state,
            fx::root_key(),
            ClientReplyPayload::Snapshot(Box::new(snapshot)),
        );

        let state = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            cx.new(|_| state)
        });
        let (window, _) =
            crate::gpui_test::open_window(cx, Some(size(px(800.), px(620.))), |_, cx| {
                cx.new(|_| Empty)
            });
        let binding_id =
            |path: &str| format!("workspace-binding/{:?}", (fx::host_id().as_str(), path));
        let app = binding_id("/local/app");
        let other = binding_id("/other/tool");
        let open = |target, window: &mut Window, cx: &mut gpui_kit::App| {
            let owner = state.clone();
            let model: &State = state.read(cx);
            prepare_editor(model, target).unwrap().open(
                model.locale(),
                move |edit, _, cx| {
                    owner.update(cx, |state, _| {
                        state.apply(Action::EditProjectWorkspace(edit));
                        state.project_workspace_error.clone().map_or(Ok(()), Err)
                    })
                },
                window,
                cx,
            );
            window.render_frame(cx);
        };
        cx.update_window(window, |_, window, cx| {
            open(Target::Workspace(None), window, cx);
            window.click("save-workspace-edit", cx);
            assert!(state.read(cx).active_project_workspace().is_none());
            window.click("workspace-editor-name", cx);
            window.input("Release", cx);
            window.click("save-workspace-edit", cx);

            let workspace = state.read(cx).active_project_workspace().unwrap();
            assert_eq!(workspace.name(), "Release");
            let id = workspace.id();
            assert!(state.read(cx).settings_open);
            assert_eq!(state.read(cx).settings_page(), SettingsPage::Workspace(id));
            state.update(cx, |state, _| {
                state.apply(Action::OpenSettingsPage(SettingsPage::Workspaces))
            });
            open(Target::Workspace(None), window, cx);
            window.click("workspace-editor-name", cx);
            window.input(" release ", cx);
            window.click("save-workspace-edit", cx);
            assert_eq!(state.read(cx).config.project_workspaces.items().len(), 1);
            assert_eq!(state.read(cx).settings_page(), SettingsPage::Workspaces);
            window.click("cancel-workspace-edit", cx);
            open(
                Target::Project {
                    workspace: id,
                    project: None,
                },
                window,
                cx,
            );
            assert!(window.try_find("workspace-editor-name").is_none());
            window.click("save-workspace-edit", cx);
            assert!(
                state
                    .read(cx)
                    .active_project_workspace()
                    .unwrap()
                    .projects()
                    .is_empty()
            );
            assert!(window.find(other.clone()).visible());
            window.click(other.clone(), cx);
            window.click("workspace-binding-search", cx);
            window.input("  COMPUTER /LOCAL EDITOR ", cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(app.clone()).visible());
            assert!(window.try_find(other.clone()).is_none());
            window.click("clean", cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find(other.clone()).visible());
            window.input("EDITOR", cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(other.clone()).is_none());
            window.click(app, cx);
            window.click("workspace-binding-search", cx);
            window.input(" missing", cx);
        })
        .unwrap();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("workspace-binding-no-matches").visible());
            window.click("save-workspace-edit", cx);

            let state = state.read(cx);
            let projects = state.active_project_workspace().unwrap().projects();
            assert_eq!(projects.len(), 2);
            assert!(
                projects
                    .iter()
                    .any(|project| project.bindings()[0].path() == "/other/tool")
            );
            let project = projects
                .iter()
                .find(|project| project.name() == "Editor")
                .unwrap();
            assert_eq!(project.name(), "Editor");
            assert_eq!(project.bindings().len(), 1);
            assert_eq!(
                project.bindings()[0].key(),
                (fx::host_id().as_str(), "/local/app")
            );
            assert_eq!(
                Config::load(&state.config_path).unwrap().project_workspaces,
                state.config.project_workspaces
            );
        })
        .unwrap();
        cx.update_window(window, |_, _, cx| {
            state.update(cx, |state, _| {
                let workspace = state.active_project_workspace().unwrap();
                let project = &workspace.projects()[0];
                let bindings = project.bindings().to_vec();
                let workspace_id = workspace.id();
                let project_id = project.id();
                state.apply(Action::EditProjectWorkspace(Edit::RenameProject {
                    workspace: workspace_id,
                    project: project_id,
                    name: "  Release editor  ".into(),
                }));
                assert!(state.project_workspace_error.is_none());
                let workspace = state.active_project_workspace().unwrap();
                let project = workspace.project(project_id).unwrap();
                assert_eq!(project.name(), "Release editor");
                assert_eq!(project.bindings(), bindings);
                assert_eq!(
                    Config::load(&state.config_path).unwrap().project_workspaces,
                    state.config.project_workspaces
                );
            });
        })
        .unwrap();
    }
}
