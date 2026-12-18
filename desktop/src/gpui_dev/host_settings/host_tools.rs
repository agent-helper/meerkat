use super::*;
use meerkat_protocol::view::{DeviceRole, HostTool, HostToolAuthState, HostToolProbe};

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let state = &view.state;
    let locale = state.locale();
    let online = state.settings_online();
    let owner = state
        .settings_slot()
        .is_some_and(|slot| slot.client.welcome.role == DeviceRole::Owner);
    let detecting = state.detecting_runtimes();

    let mut rows = Vec::new();
    let mut header = row().child(div().flex_1().min_w_0().text_sm().child(locale.text(
        "Command-line tools used by this Host for Git, worktrees, and GitHub features.",
        "宿主机用于 Git、Worktree 与 GitHub 功能的命令行工具。",
    )));
    if owner {
        header = header.child(
            action_button(
                "detect-host-tools",
                if detecting {
                    locale.text("Checking", "检测中")
                } else {
                    locale.text("Check again", "重新检测")
                },
                online && !detecting,
                DesktopAction::DetectRuntimes,
                cx,
            )
            .flex_none(),
        );
    }
    rows.push(header);

    if !online {
        rows.push(
            row()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text("Host is offline.", "Host 未连接。")),
        );
        return section(locale.text("Host tools", "基础工具"), rows, cx);
    }
    if !owner {
        rows.push(
            row()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "Only an owner can inspect Host tools.",
                    "只有所有者可以查看基础工具状态。",
                )),
        );
        return section(locale.text("Host tools", "基础工具"), rows, cx);
    }

    let Some(runtimes) = state.runtimes() else {
        rows.push(
            row()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text("Checking Host tools…", "正在检测基础工具…")),
        );
        return section(locale.text("Host tools", "基础工具"), rows, cx);
    };

    if runtimes.host_tools.is_empty() && !detecting {
        rows.push(
            row()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "Update this Host to inspect its basic tools.",
                    "更新此 Host 后即可查看基础工具状态。",
                )),
        );
        return section(locale.text("Host tools", "基础工具"), rows, cx);
    }

    for tool in [HostTool::Git, HostTool::Gh, HostTool::Ssh] {
        rows.push(tool_row(
            tool,
            state.host_tool_probe(tool),
            detecting,
            locale,
            cx,
        ));
    }

    section(locale.text("Host tools", "基础工具"), rows, cx)
}

fn tool_row(
    tool: HostTool,
    probe: Option<&HostToolProbe>,
    detecting: bool,
    locale: Locale,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    let (name, purpose) = match tool {
        HostTool::Git => (
            "Git (git)",
            locale.text(
                "Worktrees and workspace Git operations",
                "Worktree 与工作区 Git 操作",
            ),
        ),
        HostTool::Gh => (
            "GitHub CLI (gh)",
            locale.text(
                "Repository metadata, issue/PR search, and API budget",
                "仓库信息、Issue/PR 检索与 API 额度",
            ),
        ),
        HostTool::Ssh => (
            "OpenSSH (ssh)",
            locale.text(
                "SSH Git remotes (fetch, pull, clone)",
                "SSH 协议的 Git 远程操作",
            ),
        ),
    };

    let busy = detecting || probe.is_some_and(|p| p.busy);
    let result = probe.and_then(|p| p.result.as_ref());

    let mut left = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().text_sm().child(name))
        .child(div().text_xs().text_color(muted).child(purpose));

    let (status_text, status_color, sub_status): (String, Hsla, Option<String>) = match result {
        Some(Ok(resolved)) => {
            left = left.child(
                div()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(plain_path(&resolved.executable)),
            );
            let version = (!resolved.version.is_empty()).then(|| resolved.version.clone());
            match resolved.auth {
                HostToolAuthState::Authenticated => {
                    let badge = if resolved.account.is_empty() {
                        locale.text("Signed in", "已登录").into()
                    } else {
                        format!("@{}", resolved.account)
                    };
                    (badge, cx.theme().foreground, version)
                }
                HostToolAuthState::Unauthenticated => {
                    left = left.child(div().text_xs().text_color(cx.theme().warning).child(
                        locale.text(
                            "Run `gh auth login` on this Host to enable GitHub features.",
                            "请在宿主机运行 `gh auth login` 以启用 GitHub 功能。",
                        ),
                    ));
                    (
                        locale.text("Not signed in", "未登录").into(),
                        cx.theme().warning,
                        version,
                    )
                }
                HostToolAuthState::NotApplicable | HostToolAuthState::Unknown(_) => (
                    locale.text("Available", "可用").into(),
                    cx.theme().foreground,
                    version,
                ),
            }
        }
        Some(Err(error)) if error.code == "tool_not_found" => (
            locale.text("Not installed", "未安装").into(),
            cx.theme().warning,
            None,
        ),
        Some(Err(error)) => {
            left = left.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.message.clone()),
            );
            (
                locale.text("Unavailable", "不可用").into(),
                cx.theme().danger,
                None,
            )
        }
        None if busy => (locale.text("Checking", "检测中").into(), muted, None),
        None => (locale.text("Not detected", "未检测").into(), muted, None),
    };

    let right = div()
        .flex()
        .flex_col()
        .items_end()
        .flex_none()
        .gap_1()
        .child(div().text_xs().text_color(status_color).child(status_text))
        .when_some(sub_status, |col, version| {
            col.child(div().text_xs().text_color(muted).child(version))
        });

    row().child(left).child(right)
}
