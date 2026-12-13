//! Project actions use the shared Host-backed State.
pub(super) mod github;
use super::{Conversation, DesktopAction};
use crate::state::Importing;
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, IconName, Sizable, StyledExt, WindowExt,
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{DesktopProject, HostId, Provider};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogKind {
    Github,
    Remove,
    Import,
}

fn action_item(
    label: &'static str,
    entity: &WeakEntity<Conversation>,
    action: DesktopAction,
) -> PopupMenuItem {
    let entity = entity.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = entity.update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
    })
}

pub(super) fn project_menu(
    menu: PopupMenu,
    entity: &WeakEntity<Conversation>,
    host: &HostId,
    project: &DesktopProject,
    local: bool,
    locale: Locale,
) -> PopupMenu {
    use crate::system::FileOpen;
    let menu = if local
        && project.availability == meerkat_protocol::view::ProjectAvailability::Available
    {
        menu.item(action_item(
            locale.text("Browse project files", "浏览项目文件"),
            entity,
            DesktopAction::OpenProjectFiles(host.clone(), project.id.clone()),
        ))
    } else {
        menu
    };
    menu.item(
        action_item(
            if cfg!(target_os = "windows") {
                locale.text("Show in Explorer", "在资源管理器中显示")
            } else {
                locale.text("Show in Finder", "在 Finder 中显示")
            },
            entity,
            DesktopAction::OpenHostFile {
                host_id: host.clone(),
                open: FileOpen::Reveal(project.path.clone()),
            },
        )
        .disabled(!local),
    )
    .item(
        action_item(
            locale.text("Open in Terminal", "在终端中打开"),
            entity,
            DesktopAction::OpenHostFile {
                host_id: host.clone(),
                open: FileOpen::Terminal(project.path.clone()),
            },
        )
        .disabled(!local),
    )
    .item(action_item(
        locale.text("More…", "更多…"),
        entity,
        github::more((host.clone(), project.id.clone())),
    ))
    .separator()
    .item(action_item(
        locale.text("Remove project", "移除项目"),
        entity,
        DesktopAction::AskRemoveProject(host.clone(), project.path.clone(), project.name.clone()),
    ))
}

pub(super) fn add_button(
    entity: WeakEntity<Conversation>,
    host: HostId,
    locale: Locale,
) -> impl IntoElement {
    Button::new(SharedString::from(format!("add-project/{}", host.as_str())))
        .xsmall()
        .ghost()
        .icon(IconName::Plus)
        .tooltip(locale.text("Add project", "添加项目"))
        .dropdown_menu(move |menu, _, _| {
            let add_entity = entity.clone();
            let add_host = host.clone();
            menu.item(
                PopupMenuItem::new(locale.text("New project", "新建项目")).on_click(
                    move |_, window, cx| {
                        let _ = add_entity.update(cx, |view, cx| {
                            view.pick_project(add_host.clone(), window, cx)
                        });
                    },
                ),
            )
            .item(action_item(
                locale.text("Import projects", "导入项目"),
                &entity,
                DesktopAction::OpenProjectImport(host.clone()),
            ))
        })
}

pub(super) fn empty_actions(
    entity: WeakEntity<Conversation>,
    host: HostId,
    locale: Locale,
) -> impl IntoElement {
    let add_entity = entity.clone();
    let add_host = host.clone();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .pt_3()
        .child(locale.text(
            "No projects yet. Threads outside a project appear under No project.",
            "还没有项目。不在项目里的会话显示在「未关联项目」下。",
        ))
        .child(
            Button::new("empty-new-project")
                .small()
                .ghost()
                .label(locale.text("New project", "新建项目"))
                .on_click(move |_, window, cx| {
                    let _ = add_entity.update(cx, |view, cx| {
                        view.pick_project(add_host.clone(), window, cx)
                    });
                }),
        )
        .child(
            button(
                "empty-import-projects",
                locale.text("Import projects", "导入项目"),
                &entity,
                DesktopAction::OpenProjectImport(host),
            )
            .small()
            .ghost(),
        )
}

impl Conversation {
    fn pick_project(&mut self, host: HostId, window: &mut Window, cx: &mut Context<Self>) {
        let local = !self.state.is_remote_host(&host);
        let locale = self.state.locale();
        let folder_label = locale.text("Project folder", "项目目录");
        let name_label = locale.text("Project name (optional)", "项目名称（可选）");
        let folder = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if local {
                locale.text("Choose a folder", "选择目录")
            } else {
                locale.text("Folder path on this Host", "这台主机上的目录路径")
            })
        });
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(locale.text("Use the folder name", "默认使用目录名"))
        });
        let focus = folder.clone();
        let entity = cx.weak_entity();
        let refresh = [&folder, &name].map(|input| {
            cx.subscribe_in(input, window, |_, _, event, window, _| {
                if matches!(event, InputEvent::Change) {
                    window.refresh();
                }
            })
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let _refresh = &refresh;
            let name_value = name.read(cx).value();
            let trimmed = name_value.trim();
            let invalid_name =
                trimmed.chars().count() > 120 || trimmed.chars().any(char::is_control);
            let folder_value = folder.read(cx).value();
            let path = if local {
                folder_value.to_string()
            } else {
                folder_value.trim().to_owned()
            };
            let disabled = path.is_empty() || invalid_name;
            let action = DesktopAction::AddProject {
                host: host.clone(),
                path,
                name: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
            };
            let owner = entity.clone();
            let submit = move |window: &mut Window, cx: &mut App| {
                !disabled
                    && owner
                        .update(cx, |view, cx| view.dispatch(action.clone(), window, cx))
                        .is_ok()
            };
            let enter = submit.clone();
            dialog
                .title(locale.text("New project", "新建项目"))
                .on_ok(move |_, window, cx| enter(window, cx))
                .child(
                    div().flex().flex_col().gap_2().child(folder_label).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(
                                Input::new(&folder).aria_label(folder_label).readonly(local),
                            ))
                            .when(local, |row| {
                                let entity = entity.clone();
                                let folder = folder.clone();
                                row.child(
                                    Button::new("choose-project-folder")
                                        .icon(IconName::Folder)
                                        .label(locale.text("Choose", "选择"))
                                        .on_click(move |_, window, cx| {
                                            let folder = folder.clone();
                                            let _ = entity.update(cx, |view, cx| {
                                                view.pick_local_project_folder(
                                                    window,
                                                    cx,
                                                    move |_, path, window, cx| {
                                                        folder.update(cx, |folder, cx| {
                                                            folder.set_value(path, window, cx)
                                                        });
                                                        window.refresh();
                                                    },
                                                );
                                            });
                                        }),
                                )
                            }),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(name_label)
                        .child(Input::new(&name).aria_label(name_label)),
                )
                .when(invalid_name, |dialog| {
                    dialog.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(locale.text(
                                "Enter a name of up to 120 characters on one line.",
                                "请输入单行名称，最多 120 个字符。",
                            )),
                    )
                })
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            super::dialog_button(
                                "cancel-add-project",
                                locale.text("Cancel", "取消"),
                                &gpui_kit::base::actions::Cancel,
                            )
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            super::dialog_button(
                                "confirm-add-project",
                                locale.text("Add project", "添加项目"),
                                &gpui_kit::base::actions::Confirm { secondary: false },
                            )
                            .primary()
                            .disabled(disabled)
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

    fn pick_local_project_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_pick: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |view, cx| {
            let Ok(result) = picker.await else { return };
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(Some(paths)) => {
                    if let Some(path) = paths.first() {
                        let path = meerkat_presentation::paths::plain_path(
                            &std::fs::canonicalize(path)
                                .unwrap_or_else(|_| path.clone())
                                .to_string_lossy(),
                        );
                        on_pick(view, path, window, cx);
                    }
                }
                Err(error) => {
                    view.state.error = Some(error.to_string());
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }
}

fn import_folder(
    view: &Conversation,
    entity: &WeakEntity<Conversation>,
    locale: Locale,
) -> impl IntoElement {
    let entity = entity.clone();
    let host = view.state.project_host();
    let remote = host
        .as_ref()
        .is_some_and(|host| view.state.is_remote_host(host));
    div().flex().flex_col().gap_2().pt_3().border_t_1().child(
        Button::new("import-project-folder")
            .outline()
            .icon(IconName::Folder)
            .label(if remote {
                locale.text("Enter project path", "输入项目路径")
            } else {
                locale.text("Choose project folder", "选择项目文件夹")
            })
            .disabled(host.is_none() || matches!(view.state.importing(), Importing::Running))
            .on_click(move |_, window, cx| {
                let Some(host) = host.clone() else { return };
                let _ = entity.update(cx, |view, cx| {
                    if remote {
                        view.dispatch(DesktopAction::CloseProjectImport, window, cx);
                        view.pick_project(host, window, cx);
                    } else {
                        view.pick_local_project_folder(
                            window,
                            cx,
                            move |view, path, window, cx| {
                                if view.state.project_import_dialog.is_none()
                                    || view.state.project_host().as_ref() != Some(&host)
                                    || matches!(view.state.importing(), Importing::Running)
                                {
                                    return;
                                }
                                view.dispatch(DesktopAction::CloseProjectImport, window, cx);
                                view.dispatch(
                                    DesktopAction::AddProject {
                                        host,
                                        path,
                                        name: None,
                                    },
                                    window,
                                    cx,
                                );
                            },
                        );
                    }
                });
            }),
    )
}

fn button(
    id: &'static str,
    label: &'static str,
    entity: &WeakEntity<Conversation>,
    action: DesktopAction,
) -> Button {
    let entity = entity.clone();
    Button::new(id).label(label).on_click(move |_, window, cx| {
        let _ = entity.update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
    })
}

pub(super) fn sync_dialog(
    view: &mut Conversation,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let kind = if view.state.project_removal.is_some() {
        Some(DialogKind::Remove)
    } else if view.state.project_import_dialog.is_some() {
        Some(DialogKind::Import)
    } else if view.state.github_projects.page.is_some() {
        Some(DialogKind::Github)
    } else {
        None
    };
    if kind == view.project_dialog {
        if kind.is_some() {
            window.refresh();
        }
        return;
    }
    if view.project_dialog.take().is_some() {
        window.close_dialog(cx);
    }
    view.project_dialog = kind;
    let Some(kind) = kind else { return };
    let github_input = (kind == DialogKind::Github).then(|| {
        let label = view.state.locale().text("Search issues", "搜索 Issue");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(label));
        let subscription = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let query = input.read(cx).value().to_string();
                view.dispatch(
                    DesktopAction::GithubProject(
                        crate::state::github_projects::GithubProjectAction::Search(query),
                    ),
                    window,
                    cx,
                );
            }
        });
        (input, subscription)
    });
    let entity = cx.weak_entity();
    window.open_dialog(cx, move |dialog, window, cx| {
        let Some(owner) = entity.upgrade() else { return dialog };
        let icon_key = owner.read(cx).state.github_projects.page.as_ref()
            .filter(|page| page.more)
            .map(|page| page.key.clone());
        let icon = icon_key.map(|key| github::sized_project_icon(&entity, key, IconName::Folder, px(32.), window, cx));
        let view = owner.read(cx);
        let locale = view.state.locale();
        let close = match kind { DialogKind::Remove => DesktopAction::CloseRemoveProject, DialogKind::Import => DesktopAction::CloseProjectImport, DialogKind::Github => DesktopAction::GithubProject(crate::state::github_projects::GithubProjectAction::Close) };
        let close_entity = entity.clone();
        let mut dialog = dialog.on_ok(|_, _, _| false).on_close(move |_, window, cx| {
            let _ = close_entity.update(cx, |view, cx| {
                view.project_dialog = None;
                view.dispatch(close.clone(), window, cx);
            });
        });
        if let Some((input, _)) = &github_input { return github::content(dialog, &entity, input, view, icon, cx); }
        if kind == DialogKind::Remove {
            let Some((path, name)) = &view.state.project_removal else { return dialog };
            let waiting = view.state.project_removing().is_some_and(|asked| asked.waiting());
            dialog = dialog.title(locale.text("Remove project", "移除项目"))
                .child(locale.text("Remove \"{name}\" from the project list? Its folder and session files are not deleted; its threads move to No project.", "将「{name}」从项目列表移除？目录和会话文件都不会删除，其中的会话会显示在「未关联项目」下。").replace("{name}", name));
            if let Some(problem) = view.state.project_removing().and_then(|asked| crate::operation_text::problem(&asked, locale)) {
                dialog = dialog.child(div().text_color(cx.theme().danger).child(problem));
            }
            return dialog.footer(div().flex().justify_end().gap_2()
                .child(button("cancel-remove-project", locale.text("Cancel", "取消"), &entity, DesktopAction::CloseRemoveProject))
                .child(button("confirm-remove-project", if waiting { locale.text("Removing", "正在移除") } else { locale.text("Remove", "移除") }, &entity, DesktopAction::RemoveProject(path.clone())).danger().disabled(!view.state.can_remove_project())));
        }
        let Some(choice) = view.state.project_import_dialog else { return dialog };
        let running = matches!(view.state.importing(), Importing::Running);
        dialog = dialog.title(locale.text("Import projects", "导入项目")).overlay_closable(!running).keyboard(!running).close_button(!running);
        if let Importing::Done(job) = view.state.importing() {
            return dialog.children(crate::ui_support::import_dialog::result_lines(job, locale).into_iter().map(|(label, detail, failed)| {
                div().flex().flex_col().gap_1().p_3().rounded_md().border_1().border_color(cx.theme().border)
                    .child(div().font_semibold().child(label))
                    .child(div().text_sm().text_color(if failed { cx.theme().danger } else { cx.theme().muted_foreground }).child(detail))
            }))
                .child(import_folder(view, &entity, locale))
                .footer(div().flex().justify_end().gap_2()
                    .when_some(view.state.project_host(), |footer, host| footer.child(button("retry-project-import", locale.text("Back to sources", "返回来源选择"), &entity, DesktopAction::OpenProjectImport(host))))
                    .child(button("close-project-import", locale.text("Done", "完成"), &entity, DesktopAction::CloseProjectImport).primary()));
        }
        let mut sources = Vec::new();
        for (provider, checked, label, detail) in [
            (Provider::Claude, choice.claude, "Claude", locale.text("Projects listed in ~/.claude.json", "~/.claude.json 中登记的项目")),
            (Provider::Codex, choice.codex, "Codex", locale.text("Projects from Codex Desktop", "Codex Desktop 中登记的项目")),
            (Provider::Antigravity, choice.antigravity, "Antigravity (agy)", locale.text("Trusted workspaces and folders from agy sessions", "agy 中已信任的工作区和会话使用过的目录")),
        ] {
            if checked {
                sources.push(provider);
            }
            let entity = entity.clone();
            dialog = dialog.child(div().flex().flex_col().gap_1().p_3().rounded_md().border_1().border_color(cx.theme().border)
                .child(Checkbox::new(SharedString::from(format!("import/{provider:?}"))).label(label).checked(checked).disabled(running)
                .on_click(move |checked, window, cx| {
                    let _ = entity.update(cx, |view, cx| {
                        if let Some(choice) = &mut view.state.project_import_dialog {
                            match provider {
                                Provider::Claude => choice.claude = *checked,
                                Provider::Codex => choice.codex = *checked,
                                Provider::Antigravity => choice.antigravity = *checked,
                            }
                        }
                        cx.notify();
                    });
                    window.refresh();
                }))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child(detail)));
        }
        if let Importing::Idle(Some(asked)) = view.state.importing()
            && let Some(problem) = crate::operation_text::problem(&asked, locale) {
                dialog = dialog.child(div().text_color(cx.theme().danger).child(problem));
            }
        let disabled = !view.state.can_import() || sources.is_empty();
        dialog.child(import_folder(view, &entity, locale)).footer(div().flex().justify_end().gap_2()
            .child(button("cancel-project-import", locale.text("Cancel", "取消"), &entity, DesktopAction::CloseProjectImport).disabled(running))
            .child(button("confirm-project-import", if running { locale.text("Importing", "正在导入") } else { locale.text("Import", "导入") }, &entity, DesktopAction::ImportProjects(sources)).primary().disabled(disabled)))
    });
}
