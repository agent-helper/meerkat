use super::*;
use crate::state::Asked;
use meerkat_protocol::view::{ClientReplyPayload, DeviceRole, WorkspaceReply};
use meerkat_service_manager::trusted_directories;
use std::path::PathBuf;

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let state = &view.state;
    let locale = state.locale();
    let local = state.settings_page() == SettingsPage::Host(HostKey::Local);
    let owner = state
        .settings_slot()
        .is_some_and(|slot| slot.client.welcome.role == DeviceRole::Owner);
    let mut rows = Vec::new();
    let mut heading = row().child(div().flex_1().text_sm().child(if local {
        locale.text(
            "Remote Git access includes subfolders of each trusted folder.",
            "远程 Git 访问涵盖每个受信任文件夹及其子目录。",
        )
    } else {
        locale.text(
            "Manage trusted folders on the Host computer.",
            "请在 Host 所在电脑上管理受信任文件夹。",
        )
    }));
    if local {
        heading = heading.child(
            Button::new("trust-add")
                .small()
                .outline()
                .label(locale.text("Add folder", "添加文件夹"))
                .on_click(cx.listener(|_, _, window, cx| {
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
                                if let Some(path) = paths.into_iter().next() {
                                    edit(view, path, true, window, cx);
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
                })),
        );
    }
    if local || (owner && state.settings_online()) {
        heading = heading.child(
            Button::new("trust-refresh")
                .small()
                .ghost()
                .label(locale.text("Refresh", "刷新"))
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::RefreshTrustedDirectories, window, cx)
                })),
        );
    }
    rows.push(heading);
    let remote_read = state
        .settings_client
        .remote_roots
        .as_ref()
        .and_then(|(id, ticket)| {
            (state.settings_page() == SettingsPage::Host(HostKey::Remote(id.clone())))
                .then(|| state.asked(*ticket))
                .flatten()
        });
    let roots: Result<Vec<PathBuf>, String> = if local {
        state
            .settings_client
            .local_roots_error
            .clone()
            .map_or_else(|| Ok(state.settings_client.local_roots.clone()), Err)
    } else if !state.settings_online() {
        Err(locale.text("Host is offline.", "Host 未连接。").into())
    } else if !owner {
        Err(locale
            .text(
                "Only an owner can view trusted folders.",
                "只有所有者可以查看受信任文件夹。",
            )
            .into())
    } else {
        match remote_read {
            Some(Asked::Answered(ClientReplyPayload::Workspace(reply))) => match reply.as_ref() {
                WorkspaceReply::Roots(paths) => Ok(paths.iter().map(PathBuf::from).collect()),
                _ => Err(locale
                    .text("Unexpected Host response.", "Host 响应异常。")
                    .into()),
            },
            Some(Asked::Waiting) => Err(locale.text("Loading", "加载中").into()),
            Some(Asked::Failed(error)) => Err(state.workspace_error_text(&error.message)),
            Some(Asked::Error(error)) => Err(state.workspace_error_text(error)),
            _ => Err(locale
                .text("Trusted folders are unavailable.", "无法读取受信任文件夹。")
                .into()),
        }
    };
    match roots {
        Ok(roots) if roots.is_empty() => rows.push(
            row()
                .text_sm()
                .child(locale.text("No trusted folders.", "尚无受信任文件夹。")),
        ),
        Ok(roots) => {
            for path in roots {
                let label = path.display().to_string();
                rows.push(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_sm()
                                .child(meerkat_presentation::paths::plain_path(&label)),
                        )
                        .when(local, |r| {
                            r.child(
                                Button::new((ElementId::from("trust-revoke"), label))
                                    .small()
                                    .danger()
                                    .label(locale.text("Revoke", "撤销"))
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        edit(view, path.clone(), false, window, cx)
                                    })),
                            )
                        }),
                );
            }
        }
        Err(message) => rows.push(
            row()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(message),
        ),
    }
    section(locale.text("Trusted folders", "受信任文件夹"), rows, cx)
}

fn edit(
    view: &mut Conversation,
    path: PathBuf,
    grant: bool,
    window: &Window,
    cx: &mut Context<Conversation>,
) {
    if view.state.settings_page() != SettingsPage::Host(HostKey::Local) {
        return;
    }
    let Some(config) = view.state.config_path.parent().map(ToOwned::to_owned) else {
        return;
    };
    cx.spawn_in(window, async move |view, cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                if grant {
                    trusted_directories::add(&config, &path).map(|_| ())
                } else {
                    trusted_directories::remove(&config, &path).map(|_| ())
                }
            })
            .await;
        let _ = view.update_in(cx, |view, window, cx| {
            if let Err(error) = result {
                view.state.error = Some(error.to_string());
            }
            if view.state.settings_page() == SettingsPage::Host(HostKey::Local) {
                view.dispatch(DesktopAction::RefreshTrustedDirectories, window, cx);
            }
            cx.notify();
        });
    })
    .detach();
}
