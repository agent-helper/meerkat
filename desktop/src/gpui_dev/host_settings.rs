mod github;
mod host_tools;
mod port_forwards;
mod relay_trust;
mod trusted_directories;

use super::{
    Conversation, DesktopAction,
    settings::{card, row, section},
};
use crate::{
    host_setup::LocalSetupAction,
    state::{HostKey, HostTab, SettingsPage},
};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    base::StyledExt,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        dialog::{AlertDialog, DialogButtonProps},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::paths::plain_path;
use meerkat_protocol::view::Provider;

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> impl IntoElement {
    let locale = view.state.locale();
    let online = view.state.settings_online();
    let host = view.state.settings_slot();
    let local = host.is_some_and(|slot| view.state.is_local(&slot.host_id))
        || matches!(
            view.state.settings_page(),
            SettingsPage::Host(HostKey::Local)
        );
    let mut panel = div().flex().flex_col().gap_4().when_some(
        view.state
            .connection_error
            .as_ref()
            .filter(|(id, _)| view.state.settings_host_id().as_ref() == Some(id)),
        |panel, (_, error)| panel.child(div().text_color(cx.theme().danger).child(error.clone())),
    );
    let tab = view.state.host_tab();
    if let Some(editor) = connection_editor(view, cx) {
        panel = panel.child(editor);
    }
    if !local && !matches!(tab, HostTab::Usage | HostTab::Github) {
        panel = panel.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "These settings are saved on the remote Host.",
                    "这里的设置保存在远程主机上。",
                )),
        );
    }
    if !online && tab != HostTab::Overview {
        panel = panel.child(
            card(cx)
                .p_3()
                .text_sm()
                .text_color(cx.theme().warning)
                .child(locale.text(
                    "Host is offline. Settings may be out of date.",
                    "主机未连接，设置可能已过时。",
                )),
        );
    }
    if let Some(error) = host.and_then(|slot| slot.watch_error.as_ref()) {
        panel = panel.child(
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error.clone()),
        );
    }
    let header = panel;
    if host.is_none() && tab != HostTab::Overview {
        return header;
    }
    let mut panel = div().flex().flex_col().gap_3();
    match tab {
        HostTab::Overview => {
            panel = overview(view, local, cx);
        }
        HostTab::Agents => {
            panel = runtimes(view, local, cx);
        }
        HostTab::Usage => {
            panel = usage(view, cx);
        }
        HostTab::Github => panel = github::quota(view, cx),
        HostTab::Worktrees => {
            panel = worktrees(view, cx);
        }
        HostTab::Remote => {
            panel = panel.child(super::devices::render(view, local, cx));
        }
    }
    let title = match tab {
        HostTab::Overview => locale.text("Service", "服务"),
        HostTab::Agents => locale.text("Agent runtimes", "Agent 运行环境"),
        HostTab::Usage => locale.text("Usage", "用量"),
        HostTab::Github => locale.text("GitHub API budget", "GitHub API 额度"),
        HostTab::Worktrees => locale.text("Worktrees", "Worktree"),
        HostTab::Remote => locale.text("Remote control", "远程控制"),
    };
    header
        .child(
            if matches!(
                tab,
                HostTab::Usage | HostTab::Github | HostTab::Remote | HostTab::Worktrees
            ) {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(div().font_semibold().child(title))
                    .child(panel)
            } else if tab == HostTab::Agents || (local && tab == HostTab::Overview) {
                panel
            } else {
                section(title, vec![panel.p_3()], cx)
            },
        )
        .when_some(
            (!local && tab == HostTab::Overview)
                .then(|| view.state.settings_host_id())
                .flatten(),
            |content, host_id| {
                content.child(port_forwards::render(view, host, &host_id, online, cx))
            },
        )
        .when_some(
            (tab == HostTab::Overview)
                .then(|| {
                    host.and_then(|slot| slot.client.welcome.identity.config_dir.clone())
                        .or_else(|| {
                            (local
                                && !matches!(
                                    view.state.hosts.local_setup,
                                    crate::host_setup::LocalSetup::NotInstalled
                                ))
                            .then(|| {
                                view.state
                                    .config_path
                                    .parent()
                                    .map(|path| path.to_string_lossy().into_owned())
                            })
                            .flatten()
                        })
                })
                .flatten(),
            |panel, path| {
                let shown = plain_path(&path);
                panel.child(section(
                    locale.text("Folders", "文件夹"),
                    vec![
                        row()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_sm()
                                    .child(
                                        locale
                                            .text("Host configuration directory", "Host 配置目录"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(shown.clone()),
                                    ),
                            )
                            .child(
                                Button::new("host-folder")
                                    .small()
                                    .outline()
                                    .label(if local {
                                        locale.text("Open", "打开")
                                    } else {
                                        locale.text("Copy path", "拷贝路径")
                                    })
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        if local {
                                            if let Err(error) = crate::system::open_file(
                                                &crate::system::FileOpen::Reveal(path.clone()),
                                            ) {
                                                view.state.error = Some(error);
                                                cx.notify();
                                            }
                                        } else {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                shown.clone(),
                                            ));
                                        }
                                    })),
                            ),
                    ],
                    cx,
                ))
            },
        )
        .when(tab == HostTab::Overview, |panel| {
            panel
                .child(host_tools::render(view, cx))
                .child(trusted_directories::render(view, cx))
        })
}

pub(super) fn settings_dialog(
    dialog: AlertDialog,
    locale: meerkat_presentation::language::Locale,
    action: &'static str,
    variant: ButtonVariant,
) -> AlertDialog {
    dialog
        .confirm()
        .centered()
        .width(px(440.))
        .max_w(relative(0.9))
        .rounded(px(12.))
        .p_5()
        .close_button(false)
        .button_props(
            DialogButtonProps::default()
                .cancel_text(locale.text("Cancel", "取消"))
                .ok_text(action)
                .ok_variant(variant),
        )
}

type Locale = meerkat_presentation::language::Locale;

fn field(label: &'static str, input: &Entity<InputState>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .text_sm()
        .child(label)
        .child(Input::new(input))
}

fn connection_fields(
    address: &Entity<InputState>,
    relay: &Entity<InputState>,
    locale: Locale,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(field(
            locale.text(
                "Host address (optional if included in the link)",
                "Host 地址（配对链接里已有时可不填）",
            ),
            address,
        ))
        .child(field(
            locale.text("Private relay address (optional)", "私有中继地址（可选）"),
            relay,
        ))
}

pub(super) fn add_host_dialog(locale: Locale, window: &mut Window, cx: &mut Context<Conversation>) {
    let owner = cx.entity();
    let form = cx.new(|cx| {
        let link = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("meerkat://pair#…")
        });
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("192.168.50.20:7461"));
        let relay =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://relay.example.com/"));
        cx.observe(&link, |_, _, cx| cx.notify()).detach();
        cx.observe_in(
            &owner,
            window,
            |form: &mut AddHostForm, owner, window, cx| {
                use crate::hosts::RemotePairing;
                if form.submitted
                    && let RemotePairing::Paired(id) = owner.read(cx).state.hosts.pairing()
                {
                    let page = SettingsPage::Host(HostKey::Remote(id.clone()));
                    form.submitted = false;
                    window.close_dialog(cx);
                    owner.update(cx, |view, cx| {
                        view.dispatch(DesktopAction::OpenSettingsPage(page), window, cx)
                    });
                }
                cx.notify();
            },
        )
        .detach();
        AddHostForm {
            owner: owner.downgrade(),
            locale,
            link,
            address,
            relay,
            submitted: false,
            trust: relay_trust::Import::default(),
        }
    });
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let dismissed = form.downgrade();
        dialog
            .centered()
            .width(px(500.))
            .max_w(relative(0.92))
            .rounded(px(12.))
            .p_5()
            .close_button(false)
            .title(locale.text("Add Host", "新增主机"))
            .child(form.clone())
            .footer(div())
            .on_close(move |_, window, cx| {
                let dismissed = dismissed.clone();
                window.defer(cx, move |_, cx| {
                    let _ = dismissed.update(cx, |form, _| form.submitted = false);
                });
            })
    });
}

struct AddHostForm {
    owner: WeakEntity<Conversation>,
    locale: Locale,
    link: Entity<InputState>,
    address: Entity<InputState>,
    relay: Entity<InputState>,
    submitted: bool,
    trust: relay_trust::Import,
}

impl Render for AddHostForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::hosts::RemotePairing;
        let locale = self.locale;
        let owner = self.owner.upgrade();
        let host = owner.as_ref().map(|owner| &owner.read(cx).state.hosts);
        let working = host.is_some_and(|host| matches!(host.pairing(), RemotePairing::Working));
        let outcome = host.filter(|_| self.submitted).and_then(|host| {
            crate::operation_text::remote_pairing(host.pairing(), locale)
                .map(|text| (text, matches!(host.pairing(), RemotePairing::Failed(_))))
        });
        let endpoint = host.and_then(|host| host.endpoint_identity.clone());
        let ready = !working && !self.link.read(cx).unmask_value().trim().is_empty();
        let notes = cx.theme().muted_foreground;
        let fields = div().id("add-host-form").max_h(window.viewport_size().height * 0.66)
            .overflow_y_scrollbar().flex().flex_col().gap_3()
            .child(div().text_sm().child(locale.text(
                "1. On the other computer, open Settings → Hosts → Remote control and pair, or run `meerkat-host pair`.",
                "1. 在那台电脑上打开 设置 → 主机 → 远程控制 并配对，或运行 `meerkat-host pair`。")))
            .child(div().text_sm().child(locale.text(
                "2. Paste the pairing link from the Host. Verify its identity before pairing.",
                "2. 粘贴从 Host 获得的配对链接。配对前请核对其可信身份。")))
            .child(div().flex().flex_col().gap_1().text_sm().child(locale.text("Pairing link", "配对链接"))
                .child(Input::new(&self.link).mask_toggle()))
            .child(connection_fields(&self.address, &self.relay, locale))
            .child(self.relay_trust_controls(working, cx))
            .child(div().text_xs().text_color(notes).child(crate::host_settings_model::connection_note(locale)))
            .child(div().text_xs().text_color(notes).child(locale.text(
                "Private relay operators must allow this client's EndpointId before pairing.",
                "私有中继运营者须在配对前允许此客户端 EndpointId。")))
            .child(if let Some(id) = endpoint {
                Button::new("copy-endpoint").small().outline()
                    .label(locale.text("Copy client EndpointId", "复制客户端 EndpointId"))
                    .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(id.clone())))
            } else {
                Button::new("prepare-endpoint").small().outline().disabled(working)
                    .label(locale.text("Prepare client EndpointId", "准备客户端 EndpointId"))
                    .on_click(cx.listener(|form, _, window, cx| {
                        let _ = form.owner.update(cx, |view, cx| view.dispatch(DesktopAction::PreparePeerIdentity, window, cx));
                    }))
            })
            .when_some(outcome, |body, (text, failed)| body.child(
                div().text_sm().text_color(if failed { cx.theme().danger } else { notes }).child(text)))
            ;
        div().flex().flex_col().gap_3().child(fields).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("cancel")
                        .outline()
                        .label(locale.text("Cancel", "取消"))
                        .on_click(cx.listener(|form, _, window, cx| {
                            form.submitted = false;
                            window.close_dialog(cx);
                        })),
                )
                .child(
                    Button::new("pair")
                        .primary()
                        .disabled(!ready)
                        .label(if working {
                            locale.text("Pairing", "正在配对")
                        } else {
                            locale.text("Pair", "配对")
                        })
                        .on_click(cx.listener(|form, _, window, cx| {
                            let link = form.link.read(cx).unmask_value().to_string();
                            let address = form.address.read(cx).value().to_string();
                            let relay = form.relay.read(cx).value().to_string();
                            form.submitted = true;
                            let _ = form.owner.update(cx, |view, cx| {
                                view.dispatch(
                                    DesktopAction::PairRemoteHost {
                                        link,
                                        address,
                                        relay,
                                    },
                                    window,
                                    cx,
                                )
                            });
                            cx.notify();
                        })),
                ),
        )
    }
}

fn action_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    action: DesktopAction,
    cx: &mut Context<Conversation>,
) -> Button {
    Button::new(id.into())
        .small()
        .outline()
        .when(
            matches!(
                &action,
                DesktopAction::ChangeIntegration(
                    _,
                    meerkat_protocol::view::IntegrationAction::Remove
                )
            ),
            |button| button.danger(),
        )
        .label(label)
        .disabled(!enabled)
        .on_click(cx.listener(move |view, _, window, cx| view.dispatch(action.clone(), window, cx)))
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn overview(view: &Conversation, local: bool, cx: &mut Context<Conversation>) -> Div {
    use crate::{host_package::Acquire, host_setup::LocalSetup, hosts::LocalRelease};
    let state = &view.state;
    let locale = state.locale();
    let mut body = div().flex().flex_col().gap_3();
    if local {
        let title = locale.text("Service", "服务");
        if state.hosts.policy() == crate::host_setup::LocalHostPolicy::RemoteOnly {
            return section(
                title,
                vec![row().child(note(
                    locale.text(
                        "Connect to this Host to manage its service.",
                        "连接本机 Host 后可管理其服务。",
                    ),
                    cx,
                ))],
                cx,
            );
        }
        let mut rows = Vec::new();
        let description = |label| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .text_sm()
                .child(label)
        };
        let muted = cx.theme().muted_foreground;
        let detail = |text: String| div().text_xs().text_color(muted).child(text);
        let setup = &state.hosts.local_setup;
        let free = !matches!(setup, LocalSetup::Working(_)) && !state.local_host_preparing();
        let getting = free
            && !matches!(
                state.hosts.release,
                LocalRelease::Checking | LocalRelease::Fetching
            );
        let mut status = description(locale.text("Status", "状态"));
        if let Some(message) = crate::operation_text::local_setup(setup, locale) {
            status = status.child(detail(message));
        } else if matches!(setup, LocalSetup::Ready { .. })
            && state.hosts.local_process_id().is_none()
        {
            status = status.child(detail(locale.text("Running", "运行中").into()));
        } else if !matches!(setup, LocalSetup::Ready { .. }) {
            status = status.child(detail(locale.text("Not connected", "未连接").into()));
        }
        if let Some(pid) = state.hosts.local_process_id() {
            let mut process = format!("pid {pid}");
            if let Some(peer) = state
                .local_remote_status()
                .and_then(|status| status.peer.as_ref())
            {
                use meerkat_protocol::view::ListenerState;
                process.push_str(" · ");
                process.push_str(match peer.state {
                    ListenerState::Listening => locale.text("remote control on", "远程控制已开启"),
                    ListenerState::Failed => {
                        locale.text("remote control couldn't listen", "远程控制未能监听")
                    }
                    _ => locale.text("remote control off", "远程控制未开启"),
                });
                if let Some(address) = &peer.bound_address {
                    process.push_str(&format!(" · UDP {address}"));
                }
            }
            status = status.child(detail(process));
        }
        if matches!(setup, LocalSetup::Mismatch { .. }) && !state.hosts.host_is_older() {
            status = status.child(note(
                locale.text(
                    "Update Meerkat to use this Host.",
                    "请更新 Meerkat 以使用此 Host。",
                ),
                cx,
            ));
        }
        let mut controls = div().flex().flex_wrap().gap_2();
        for (step, enabled) in crate::host_settings_model::steps(state) {
            use crate::host_settings_model::Step;
            let action = match step {
                Step::InstallBundled => DesktopAction::InstallBundledHost,
                Step::Start => DesktopAction::SetupLocalHost(LocalSetupAction::Start),
                Step::TryAgain => DesktopAction::SetupLocalHost(LocalSetupAction::Connect),
                Step::InstallFromFile => {
                    controls = controls.child(host_file_button(step.label(locale), enabled, cx));
                    continue;
                }
            };
            controls = controls.child(action_button(
                step.label(locale),
                step.label(locale),
                enabled,
                action,
                cx,
            ));
        }
        if matches!(setup, LocalSetup::Ready { .. }) {
            for (id, label, action) in [
                (
                    "restart",
                    locale.text("Restart", "重启"),
                    LocalSetupAction::Restart {
                        cancel_running: false,
                    },
                ),
                (
                    "stop",
                    locale.text("Stop", "停止"),
                    LocalSetupAction::Stop {
                        cancel_running: false,
                    },
                ),
            ] {
                controls = controls.child(action_button(
                    id,
                    label,
                    free,
                    DesktopAction::SetupLocalHost(action),
                    cx,
                ));
            }
        }
        rows.push(row().child(status).child(controls));
        if let Some(command) = state
            .hosts
            .dev_command
            .as_ref()
            .filter(|_| matches!(setup, LocalSetup::NotInstalled | LocalSetup::Stopped))
        {
            let command = command.clone();
            rows.push(
                row()
                    .child(
                        description(locale.text("Development command", "开发启动命令"))
                            .child(detail(command.clone())),
                    )
                    .child(
                        Button::new("copy-host-command")
                            .small()
                            .outline()
                            .label(locale.text("Copy command", "复制命令"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()))
                            }),
                    ),
            );
        }
        let mut version_info = description(locale.text("Version", "版本"));
        if let Some(version) = state.hosts.local_version() {
            version_info = version_info.child(detail(format!("Host {version}")));
        }
        let mut versions = div().flex().flex_wrap().gap_2().child(action_button(
            "check-host-version",
            locale.text("Check bundled version", "检查随包版本"),
            getting,
            DesktopAction::CheckHostRelease,
            cx,
        ));
        if cfg!(any(debug_assertions, feature = "diagnostics"))
            && matches!(setup, LocalSetup::Ready { .. } | LocalSetup::Stopped)
        {
            versions = versions.child(host_file_button(
                locale.text("Update from a file", "从文件更新"),
                getting,
                cx,
            ));
        }
        rows.push(row().child(version_info).child(versions));
        let mut updates = div().flex().flex_wrap().gap_2();
        if let LocalRelease::Ready(package) = &state.hosts.release {
            if let Some(action) = state.hosts.package_action(package) {
                if matches!(action, LocalSetupAction::Replace(_)) {
                    updates = updates.child(
                        Button::new("replace-host")
                            .small()
                            .danger()
                            .disabled(!free)
                            .label(locale.text("Stop and update", "停止并更新"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                confirm_action(
                                    view,
                                    locale.text(
                                        "Stop this Host and update it?",
                                        "停止此 Host 并更新？",
                                    ),
                                    locale.text("Stop and update", "停止并更新"),
                                    DesktopAction::SetupLocalHost(action.clone()),
                                    window,
                                    cx,
                                )
                            })),
                    );
                } else {
                    updates = updates.child(action_button(
                        "apply-host",
                        locale.text("Update Host", "更新 Host"),
                        free,
                        DesktopAction::SetupLocalHost(action),
                        cx,
                    ));
                }
            }
            updates = updates.child(action_button(
                "discard-host",
                locale.text("Discard", "放弃"),
                free,
                DesktopAction::AcquireHost(Acquire::Discard(package.staged.clone())),
                cx,
            ));
        }
        if let Some((message, failed)) = crate::operation_text::local_release(
            &state.hosts.release,
            !matches!(setup, LocalSetup::NotInstalled),
            locale,
        ) {
            rows.push(
                row()
                    .child(description(locale.text("Host update", "Host 更新")).child(
                        detail(message).when(failed, |text| text.text_color(cx.theme().danger)),
                    ))
                    .child(updates),
            );
        }
        if let Some(update) = &state.hosts.last_update {
            rows.push(row().child(detail(crate::operation_text::local_update(update, locale))));
        }
        if !matches!(setup, LocalSetup::NotInstalled) {
            let label = locale.text("Start the Host service at login", "登录后启动 Host 服务");
            let mut auto_start = description(label).child(detail(locale.text("The service runs independently of Meerkat, so remote devices can connect any time.", "服务独立于 Meerkat 运行，远程设备也能随时连上。").into()));
            if let Some(Err(error)) = &state.hosts.auto_start {
                auto_start = auto_start.child(detail(error.clone()).text_color(cx.theme().danger));
            }
            rows.push(
                row().child(auto_start).child(
                    Switch::new("host-auto-start")
                        .small()
                        .accessibility_label(label)
                        .checked(matches!(state.hosts.auto_start, Some(Ok(true))))
                        .disabled(!free)
                        .on_change(cx.listener(|view, enabled: &bool, window, cx| {
                            view.dispatch(
                                DesktopAction::SetupLocalHost(LocalSetupAction::SetAutoStart(
                                    *enabled,
                                )),
                                window,
                                cx,
                            )
                        })),
                ),
            );
        }
        body = body.child(section(title, rows, cx)).child(detail(locale.text("Meerkat includes the Host. After updating Meerkat, you can update the Host separately here.", "Host 由 Meerkat 随包提供。更新 Meerkat 后，可在这里单独更新 Host。").into()));
    } else if let Some(slot) = state.settings_slot() {
        use crate::hosts::{AutoStartNote, RemoteMaintenance};
        let id = &slot.host_id;
        body = body.child(note(
            format!("Host {}", slot.client.welcome.identity.service_version),
            cx,
        ));
        if state.hosts.manages(id) {
            let manage = &slot.manage;
            let idle = state.settings_online() && !manage.restarting && manage.working.is_none();
            let mut controls = div().flex().gap_2().child(action_button(
                "remote-stop",
                locale.text("Stop", "停止"),
                idle,
                DesktopAction::MaintainRemoteHost {
                    host_id: id.clone(),
                    action: RemoteMaintenance::Stop,
                    cancel_running: false,
                },
                cx,
            ));
            if manage.supervised != Some(false) {
                controls = controls.child(action_button(
                    "remote-restart",
                    locale.text("Restart", "重启"),
                    idle,
                    DesktopAction::MaintainRemoteHost {
                        host_id: id.clone(),
                        action: RemoteMaintenance::Restart,
                        cancel_running: false,
                    },
                    cx,
                ));
            } else {
                body = body.child(note(locale.text("This Host is not managed by a system service. Start it again with the CLI on that computer.", "该 Host 未由系统服务管理，请在那台电脑上用 CLI 再次启动。"), cx));
            }
            body = body.child(controls);
            if let Some(enabled) = manage
                .auto_start
                .filter(|_| manage.supervised != Some(false))
            {
                let id = id.clone();
                body = body.child(
                    Switch::new("remote-auto-start")
                        .checked(enabled)
                        .disabled(!idle)
                        .label(
                            locale.text("Start the Host service at login", "登录后启动 Host 服务"),
                        )
                        .on_change(cx.listener(move |view, enabled: &bool, window, cx| {
                            view.dispatch(
                                DesktopAction::SetRemoteAutoStart {
                                    host_id: id.clone(),
                                    enabled: *enabled,
                                },
                                window,
                                cx,
                            )
                        })),
                );
            }
            if let Some(error) = &manage.failed {
                body = body.child(div().text_color(cx.theme().danger).child(error.clone()));
            }
            if let Some(note_text) = &manage.auto_start_note {
                body = body.child(note(
                    match note_text {
                        AutoStartNote::TryLater => {
                            locale.text("Try again later.", "稍后再试。").to_owned()
                        }
                        AutoStartNote::Failed(error) => error.clone(),
                    },
                    cx,
                ));
            }
            if let Some((_, reasons)) = &manage.busy {
                let id = id.clone();
                body = body
                    .child(note(reasons.join("\n"), cx))
                    .child(action_button(
                        "remote-cancel-busy",
                        locale.text("Not now", "暂不操作"),
                        true,
                        DesktopAction::DismissRemoteBusy(id.clone()),
                        cx,
                    ))
                    .child(
                        Button::new("remote-force")
                            .small()
                            .danger()
                            .label(locale.text("Cancel tasks and continue", "中止任务并继续"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                confirm_action(
                                    view,
                                    locale.text(
                                        "Cancel running tasks on this Host?",
                                        "中止此 Host 上正在运行的任务？",
                                    ),
                                    locale.text("Cancel tasks and continue", "中止任务并继续"),
                                    DesktopAction::ForceRemoteBusy(id.clone()),
                                    window,
                                    cx,
                                )
                            })),
                    );
            }
        }
        if slot
            .client
            .welcome
            .managed_connection
            .as_ref()
            .is_some_and(|managed| !managed.relay_ready)
        {
            body = body.child(note(
                locale.text(
                    "Remote relay access was pending at connection time",
                    "本次连接建立时，远程中继授权仍在同步",
                ),
                cx,
            ));
        }
    } else {
        body = body.child(note(
            locale.text(
                "Connect to this Host to see its service status.",
                "连接此 Host 后可查看服务状态。",
            ),
            cx,
        ));
    }
    if let Some(metrics_card) = super::status_monitor::host_overview_card(view, cx) {
        body = body.child(metrics_card);
    }
    body
}

fn host_file_button(label: &'static str, enabled: bool, cx: &mut Context<Conversation>) -> Button {
    Button::new(label)
        .small()
        .outline()
        .disabled(!enabled)
        .label(label)
        .on_click(cx.listener(|view, _, window, cx| {
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            {
                #[cfg(target_os = "macos")]
                use crate::macos::choose_file;
                #[cfg(target_os = "windows")]
                use crate::windows_file_dialog::choose_file;
                let locale = view.state.locale();
                if let Some(path) = choose_file(
                    None,
                    locale.text("Choose the Meerkat Host program", "选择 Meerkat Host 程序"),
                    locale.text("Choose", "选择"),
                ) {
                    view.dispatch(
                        DesktopAction::AcquireHost(crate::host_package::Acquire::File(path)),
                        window,
                        cx,
                    );
                }
            }
        }))
}

pub(super) fn confirm_action(
    view: &Conversation,
    title: &'static str,
    label: &'static str,
    action: DesktopAction,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let owner = cx.weak_entity();
    let locale = view.state.locale();
    let origin = view.state.settings_host_id();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let origin = origin.clone();
        let owner = owner.clone();
        let action = action.clone();
        settings_dialog(dialog, locale, label, ButtonVariant::Danger)
            .title(title)
            .on_ok(move |_, window, cx| {
                let _ = owner.update(cx, |view, cx| {
                    if view.state.settings_host_id() == origin {
                        view.dispatch(action.clone(), window, cx);
                    }
                });
                true
            })
    });
}

fn runtime_detail(text: impl Into<SharedString>, cx: &Context<Conversation>) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn runtimes(view: &Conversation, local: bool, cx: &mut Context<Conversation>) -> Div {
    use meerkat_protocol::view::{IntegrationAction, IntegrationState, LoginEnvironmentState};
    let state = &view.state;
    let locale = state.locale();
    let online = state.settings_online();
    let detecting = state.detecting_runtimes();
    let mut body = div().text_sm().flex().flex_col().gap_3().child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                runtime_detail(
                    locale.text(
                        "Uses installed CLIs or desktop apps; empty paths are auto-detected.",
                        "使用已安装的 CLI 或桌面 App，路径留空则自动检测。",
                    ),
                    cx,
                )
                .flex_1(),
            )
            .child(
                action_button(
                    "detect-runtimes",
                    if detecting {
                        locale.text("Detecting", "检测中")
                    } else {
                        locale.text("Check runtimes and hooks", "检测运行环境与 Hook")
                    },
                    online && !detecting,
                    DesktopAction::DetectRuntimes,
                    cx,
                )
                .flex_none(),
            ),
    );
    if let Some(runtimes) = state
        .runtimes()
        .filter(|runtimes| runtimes.login_env == LoginEnvironmentState::Fallback)
    {
        body = body.child(runtime_detail(
            format!(
                "{}{}",
                locale.text(
                    "Using Meerkat's own environment: ",
                    "正在使用 Meerkat 自身的环境："
                ),
                runtimes
                    .login_env_error
                    .as_ref()
                    .map(|e| e.message.as_str())
                    .unwrap_or_default()
            ),
            cx,
        ));
    }
    for provider in [Provider::Codex, Provider::Claude, Provider::Antigravity] {
        let title = match provider {
            Provider::Codex => "Codex",
            Provider::Claude => "Claude",
            Provider::Antigravity => "Antigravity",
        };
        let path = state.runtime_path(provider);
        let result = state
            .runtime_probe(provider)
            .and_then(|probe| probe.result.as_ref());
        let status = match result {
            Some(Ok(_)) => locale.text("Available", "可用"),
            Some(Err(error)) if path.is_empty() && error.code == "runtime_not_found" => {
                locale.text("Not installed", "未安装")
            }
            Some(Err(_)) => locale.text("Unavailable", "不可用"),
            None if detecting => locale.text("Detecting", "检测中"),
            None => locale.text("Not detected", "未检测"),
        };
        let mut runtime = card(cx).p_3().flex().flex_col().gap_3().child(
            row()
                .px_0()
                .py_0()
                .min_h(px(28.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(super::agent_icon(provider, 18.))
                        .child(title),
                )
                .child(runtime_detail(status, cx)),
        );
        let mut controls = div().flex().items_center().gap_2().child(
            div()
                .w(px(96.))
                .flex_none()
                .child(locale.text("Path", "路径")),
        );
        if let Some(input) = state
            .settings_host_id()
            .and_then(|host| view.runtime_inputs.paths.get(&host))
            .map(|fields| fields.input(provider))
        {
            controls = controls.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(input).disabled(!online)),
            );
        }
        if local {
            controls = controls.child(
                Button::new(SharedString::from(format!("choose-{title}")))
                    .small()
                    .outline()
                    .disabled(!online)
                    .label(locale.text("Choose", "选择"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        #[cfg(any(target_os = "macos", target_os = "windows"))]
                        {
                            #[cfg(target_os = "macos")]
                            use crate::macos::choose_file;
                            #[cfg(target_os = "windows")]
                            use crate::windows_file_dialog::choose_file;
                            if let Some(chosen) = choose_file(
                                None,
                                locale.text("Choose Agent executable", "选择 Agent 可执行文件"),
                                locale.text("Choose", "选择"),
                            ) {
                                let chosen =
                                    crate::runtime_pick::bundled_executable(provider, &chosen)
                                        .unwrap_or(chosen);
                                view.dispatch(
                                    DesktopAction::ChooseRuntimePath(
                                        provider,
                                        chosen.to_string_lossy().into_owned(),
                                    ),
                                    window,
                                    cx,
                                );
                            }
                        }
                    })),
            );
        }
        controls = controls.child(
            Button::new(SharedString::from(format!("reset-{title}")))
                .small()
                .outline()
                .disabled(!online || path.is_empty())
                .label(locale.text("Use automatic", "恢复自动"))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.dispatch(
                        DesktopAction::EditRuntimePath(provider, String::new()),
                        window,
                        cx,
                    );
                    view.dispatch(DesktopAction::RuntimePathLeft(provider), window, cx);
                })),
        );
        runtime = runtime.child(controls);
        match result {
            Some(Ok(found)) => {
                if found.source != meerkat_protocol::view::RuntimeSource::Custom {
                    runtime = runtime.child(
                        div()
                            .pl(px(104.))
                            .child(runtime_detail(plain_path(&found.executable), cx)),
                    );
                }
                runtime = runtime.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(96.))
                                .flex_none()
                                .child(locale.text("Version", "版本")),
                        )
                        .child(runtime_detail(
                            format!(
                                "{} · {}",
                                found.version,
                                match found.source {
                                    meerkat_protocol::view::RuntimeSource::Custom =>
                                        locale.text("custom path", "手动指定"),
                                    meerkat_protocol::view::RuntimeSource::Cached =>
                                        locale.text("cached", "缓存"),
                                    meerkat_protocol::view::RuntimeSource::Path =>
                                        locale.text("from PATH", "来自 PATH"),
                                    meerkat_protocol::view::RuntimeSource::Installed =>
                                        locale.text("install folder", "安装目录"),
                                    meerkat_protocol::view::RuntimeSource::Desktop =>
                                        locale.text("desktop app", "桌面 App"),
                                    _ => locale.text("found", "已找到"),
                                }
                            ),
                            cx,
                        )),
                );
            }
            Some(Err(error)) if path.is_empty() && error.code == "runtime_not_found" => {
                runtime = runtime.child(runtime_detail(locale.text(
                    "No usable installation detected on this Host. Install the Agent there and detect again, or specify its executable path above.",
                    "未在这台主机上检测到可用安装。请在该主机安装 Agent 后重新检测，或在上方指定可执行文件路径。",
                ), cx));
            }
            Some(Err(error)) => {
                runtime = runtime.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error.message.clone()),
                );
            }
            None => {}
        }
        if let Some(problem) = state
            .settings_client
            .path_edits
            .get(&provider)
            .and_then(|ticket| state.asked(*ticket))
            .and_then(|asked| crate::operation_text::problem(&asked, locale))
        {
            runtime = runtime.child(div().text_xs().text_color(cx.theme().danger).child(problem));
        }
        if let Some(status) = state.integration_status(provider).filter(|status| {
            status.supported && (provider == Provider::Antigravity || matches!(result, Some(Ok(_))))
        }) {
            let busy = state.integration_busy(provider);
            let (details, problem) = crate::host_settings_model::hook_details(status, locale);
            let agy = provider == Provider::Antigravity;
            let waiting =
                status.state == IntegrationState::Installed && status.trusted == Some(false);
            let installed = matches!(
                status.state,
                IntegrationState::Installed | IntegrationState::Outdated
            );
            let text = match status.state {
                _ if busy => locale.text("Working", "正在处理"),
                _ if status.disabled => locale.text("Disabled", "已停用"),
                _ if waiting => locale.text("Waiting for trust", "待信任"),
                IntegrationState::Installed if agy => locale.text("Configured", "已配置"),
                IntegrationState::Installed
                    if provider == Provider::Codex && status.trusted == Some(true) =>
                {
                    locale.text("Trusted", "已信任")
                }
                IntegrationState::Installed if provider == Provider::Codex => {
                    locale.text("Trust unknown", "信任状态未知")
                }
                IntegrationState::Installed => locale.text("Installed", "已安装"),
                IntegrationState::Outdated => locale.text("Update needed", "需要更新"),
                IntegrationState::Unknown(_) => locale.text("Checking", "正在检查"),
                IntegrationState::Unavailable => locale.text("Unavailable", "不可用"),
                _ => locale.text("Not installed", "未安装"),
            };
            let integration_label = runtime_detail(
                format!("{} · {text}", locale.text("Hook health", "Hook 诊断")),
                cx,
            );
            let mut buttons = div().flex().flex_wrap().gap_2();
            let mut actions = Vec::new();
            if !matches!(
                status.state,
                IntegrationState::Unknown(_) | IntegrationState::Unavailable
            ) {
                if waiting {
                    actions.push((locale.text("Trust", "信任"), IntegrationAction::Trust));
                }
                if !installed
                    || (provider == Provider::Claude && !waiting)
                    || (agy && problem && !status.can_test_forwarder)
                {
                    actions.push((
                        if status.disabled && provider == Provider::Claude {
                            locale.text("Enable", "启用")
                        } else if agy && installed {
                            locale.text("Repair", "修复")
                        } else if installed {
                            locale.text("Update", "更新")
                        } else if provider == Provider::Codex {
                            locale.text("Install and trust", "安装并信任")
                        } else {
                            locale.text("Install", "安装")
                        },
                        IntegrationAction::Install,
                    ));
                }
                if status.can_test_forwarder && installed {
                    if problem {
                        actions.push((
                            locale.text("Repair forwarder", "修复转发器"),
                            IntegrationAction::RepairForwarder,
                        ));
                    } else if status.hook_forwarder == "current" {
                        actions.push((
                            locale.text("Test connection", "测试连接"),
                            IntegrationAction::TestForwarder,
                        ));
                    }
                }
                if installed || status.disabled {
                    actions.push((locale.text("Remove", "移除"), IntegrationAction::Remove));
                }
            }
            for (label, action) in actions {
                buttons = buttons.child(action_button(
                    format!("{title}-{label}"),
                    label,
                    online
                        && !busy
                        && !detecting
                        && (matches!(
                            action,
                            IntegrationAction::Remove
                                | IntegrationAction::TestForwarder
                                | IntegrationAction::RepairForwarder
                        ) || matches!(result, Some(Ok(_)))),
                    DesktopAction::ChangeIntegration(provider, action),
                    cx,
                ));
            }
            runtime = runtime.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .flex_wrap()
                    .child(integration_label)
                    .child(buttons),
            );
            if agy {
                runtime = runtime.child(runtime_detail(
                    locale.text(
                        "Global on this Host · ~/.gemini/config/hooks.json",
                        "该主机全局配置 · ~/.gemini/config/hooks.json",
                    ),
                    cx,
                ));
            }
            if !status.hook_forwarder.is_empty() {
                let detail = runtime_detail(details, cx);
                runtime = runtime.child(if problem && installed {
                    detail.text_color(cx.theme().danger)
                } else {
                    detail
                });
            }
            if !status.recent_hooks.is_empty() {
                let mut history = div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(runtime_detail(locale.text("Recent events", "最近事件"), cx));
                let offset = meerkat_presentation::time::utc_offset();
                for (at, name) in &status.recent_hooks {
                    let sec = ((*at % 86400) as i64 + offset).rem_euclid(86400);
                    history = history.child(runtime_detail(
                        format!(
                            "{:02}:{:02}:{:02}  {name}",
                            sec / 3600,
                            sec / 60 % 60,
                            sec % 60
                        ),
                        cx,
                    ));
                }
                runtime = runtime.child(history);
            }
            if let Some(error) = &status.error {
                runtime = runtime.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error.message.clone()),
                );
            }
            for message in crate::host_settings_model::integration_notices(state, provider) {
                runtime = runtime.child(runtime_detail(message, cx));
            }
        }
        body = body.child(runtime);
    }
    body = body.child(card(cx).p_3().flex().flex_col().gap_2()
        .child(div().flex().items_center().justify_between().gap_3()
            .child(locale.text("Hide sessions imported from Claude", "隐藏从 Claude 导入的会话"))
            .child(Switch::new("hide-claude-imports")
                .checked(state.hides_claude_imports()).disabled(!online)
                .accessibility_label(locale.text("Hide sessions imported from Claude", "隐藏从 Claude 导入的会话"))
                .on_change(cx.listener(|view, enabled: &bool, window, cx| {
                    view.dispatch(DesktopAction::SetHideClaudeImports(*enabled), window, cx);
                }))))
        .child(runtime_detail(locale.text("Only copies whose Claude session is still listed and that were not continued in Codex.", "仅隐藏 Claude 原会话仍在列表、且导入后未在 Codex 中继续的副本。"), cx)));
    if let Some(problem) = state
        .settings_client
        .hide_imports
        .and_then(|(_, ticket)| state.asked(ticket))
        .and_then(|asked| crate::operation_text::problem(&asked, locale))
    {
        body = body.child(div().text_xs().text_color(cx.theme().danger).child(problem));
    }
    if let Some(host) = state.settings_host_id() {
        body = body.child(div().flex().justify_end().child(action_button(
            "import-projects",
            locale.text("Import projects", "导入项目"),
            online,
            DesktopAction::OpenProjectImport(host),
            cx,
        )));
    }
    body
}

fn worktrees(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let state = &view.state;
    let locale = state.locale();
    let online = state.settings_online();
    let check = state
        .worktree_page
        .check
        .and_then(|ticket| state.asked(ticket));
    let checking = check.as_ref().is_some_and(|asked| asked.waiting());
    let heading = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(div().text_sm().font_semibold().child(locale.text(
            "Worktrees created for new sessions",
            "Meerkat 为新会话创建的 Worktree",
        )))
        .child(action_button(
            "refresh-worktrees",
            locale.text("Refresh", "刷新"),
            online && !checking,
            DesktopAction::CheckWorktrees,
            cx,
        ));
    let mut body = div().flex().flex_col().gap_3().child(heading);
    let error = check
        .as_ref()
        .and_then(|asked| crate::operation_text::problem(asked, locale))
        .or_else(|| {
            state
                .worktrees()
                .and_then(|page| page.error.as_ref())
                .map(|e| e.message.clone())
        });
    let records = state.listed_worktrees();
    if let Some(error) = error {
        body = body.child(
            card(cx)
                .p_3()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error),
        );
    } else if records.is_empty() {
        let message = if !online {
            locale.text("No cached worktrees.", "没有已缓存的 Worktree。")
        } else if checking || state.worktrees().is_none() {
            locale.text("Reading worktrees", "正在读取 Worktree")
        } else {
            locale.text(
                "No worktrees yet. Start a session in a new worktree to see it here.",
                "尚无 Worktree。新会话选择「新 Worktree」运行后，会显示在这里。",
            )
        };
        body = body.child(card(cx).p_3().child(note(message, cx)));
    }
    if !records.is_empty() {
        let count = records.len();
        let entity = cx.weak_entity();
        let sessions: std::collections::HashMap<_, _> = state
            .settings_slot()
            .and_then(|slot| slot.read_model.snapshot())
            .into_iter()
            .flat_map(|(snapshot, _)| snapshot.sessions.iter())
            .filter_map(|s| {
                Some((
                    (s.address.provider, s.native_id.clone()?),
                    (s.title.clone(), s.address.clone()),
                ))
            })
            .collect();
        let list = uniform_list("host-worktree-list", count, move |range, _, cx| {
            entity
                .update(cx, |view, cx| {
                    range
                        .map(|index| {
                            worktree_row(view, records[index].clone(), &sessions, index > 0, cx)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .h(px((count.min(4) * 132) as f32));
        body = body.child(card(cx).child(list));
    }
    if let Some(removed) = state
        .worktree_removed()
        .filter(|removed| removed.branch_kept == Some(true))
        && let Some(id) = &removed.worktree_id
    {
        body = body.child(note(
            format!(
                "meerkat/{id} · {}",
                locale.text(
                    "Branch has unmerged commits and was kept.",
                    "分支有未合并的提交，已保留。"
                )
            ),
            cx,
        ));
    }
    body
}

fn worktree_row(
    view: &Conversation,
    record: meerkat_protocol::view::WorktreeRecord,
    sessions: &std::collections::HashMap<
        (Provider, String),
        (String, meerkat_protocol::view::SessionAddress),
    >,
    divider: bool,
    cx: &mut Context<Conversation>,
) -> Div {
    use crate::state::Removing;
    let state = &view.state;
    let locale = state.locale();
    let online = state.settings_online();
    let removing = state.worktree_removing(&record.id);
    let running = matches!(removing, Some(Removing::Running));
    let dirty = record
        .error
        .as_ref()
        .is_some_and(|error| error.code == "worktree_dirty");
    let id = record.id.clone();
    let project = std::path::Path::new(&plain_path(&record.main))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| plain_path(&record.main));
    let date = meerkat_presentation::time::local_date(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(record.created_ms),
        meerkat_presentation::time::utc_offset(),
    );
    let mut details = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
        .child(
            div()
                .w_full()
                .truncate()
                .text_sm()
                .font_semibold()
                .child(record.branch),
        )
        .child(
            div()
                .w_full()
                .truncate()
                .text_xs()
                .child(format!("{project} · {date}")),
        )
        .child(
            div()
                .w_full()
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(plain_path(&record.path)),
        );
    if record.state == meerkat_protocol::view::WorktreeRecordState::Creating {
        details = details.child(note(locale.text("Incomplete", "创建未完成"), cx));
    } else if let Some(owner) = record.owner {
        let session = sessions.get(&(owner.provider, owner.native_session_id.clone()));
        let title = session
            .map(|(title, _)| title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| locale.text("Conversation", "会话").into());
        let address = session.map(|(_, address)| address.clone()).or_else(|| {
            meerkat_protocol::view::SessionAddress::new(owner.provider, &owner.native_session_id)
                .ok()
        });
        if let (Some(host), Some(address)) = (state.settings_host_id(), address) {
            details = details.child(
                Button::new(SharedString::from(format!("owner-{id}")))
                    .small()
                    .ghost()
                    .label(title)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dispatch(DesktopAction::CloseSettings, window, cx);
                        view.dispatch(
                            DesktopAction::Select(crate::state::Selection::session(
                                &host, &address,
                            )),
                            window,
                            cx,
                        );
                    })),
            );
        }
    } else {
        details = details.child(note(locale.text("Unused", "未使用"), cx));
    }
    if let Some(Removing::Refused(asked)) = removing
        && let Some(problem) = crate::operation_text::problem(&asked, locale)
    {
        details = details.child(div().text_color(cx.theme().danger).child(problem));
    }
    if let Some(error) = record.error {
        details = details.child(
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error.message),
        );
    }
    row()
        .h(px(132.))
        .overflow_hidden()
        .when(divider, |r| r.border_t_1().border_color(cx.theme().border))
        .child(details)
        .child(
            Button::new(SharedString::from(format!("delete-{id}")))
                .small()
                .danger()
                .disabled(!online || record.busy || running)
                .label(if running {
                    locale.text("Deleting", "正在删除")
                } else if dirty {
                    locale.text("Delete anyway", "仍然删除")
                } else {
                    locale.text("Delete", "删除")
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    confirm_action(
                        view,
                        if dirty {
                            locale.text(
                                "Delete this worktree and its uncommitted changes?",
                                "删除此 worktree 及其中未提交的改动？",
                            )
                        } else {
                            locale.text("Delete this worktree?", "删除此 worktree？")
                        },
                        locale.text("Delete worktree", "确定删除"),
                        DesktopAction::RemoveWorktree {
                            id: id.clone(),
                            force: dirty,
                        },
                        window,
                        cx,
                    )
                })),
        )
}

fn usage(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    use meerkat_protocol::view::AccountUsageState;
    let state = &view.state;
    let locale = state.locale();
    let host = state.settings_host_id();
    let host_name = state
        .settings_slot()
        .map(|slot| state.host_name(&slot.host_id))
        .unwrap_or_else(|| locale.text("This computer", "本机").to_owned());
    let description = match locale {
        meerkat_presentation::language::Locale::English => {
            format!("Agent account usage on {host_name}.")
        }
        meerkat_presentation::language::Locale::Chinese => {
            format!("{host_name} 上各 Agent 账号的套餐用量。")
        }
    };
    let toolbar = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(note(description, cx))
        .child(action_button(
            "refresh-usage",
            locale.text("Refresh", "刷新"),
            state.settings_online()
                && !crate::state::USAGE_AGENTS.into_iter().any(|agent| {
                    host.as_ref()
                        .and_then(|h| state.account_usage(h, agent))
                        .is_some_and(|v| v.state == AccountUsageState::Loading)
                }),
            DesktopAction::RefreshAccountUsage,
            cx,
        ));
    let mut agents = card(cx);
    for provider in crate::state::USAGE_AGENTS {
        let value = host
            .as_ref()
            .and_then(|host| state.account_usage(host, provider));
        let setup = value.and_then(|v| v.error.as_ref()).map(|_| {
            action_button(
                SharedString::from(format!("usage-setup-{provider:?}")),
                locale.text("Agent runtimes", "Agent 运行环境"),
                true,
                DesktopAction::SetHostTab(HostTab::Agents),
                cx,
            )
        });
        agents = agents.child(
            agent_usage(provider, value, locale, setup, cx)
                .when(provider != Provider::Codex, |row| {
                    row.border_t_1().border_color(cx.theme().border)
                }),
        );
    }
    div().flex().flex_col().gap_3().child(toolbar).child(agents)
}

pub(super) fn agent_usage(
    provider: Provider,
    value: Option<&meerkat_protocol::view::AccountUsageView>,
    locale: meerkat_presentation::language::Locale,
    setup: Option<Button>,
    cx: &App,
) -> Div {
    use meerkat_presentation::time;
    use meerkat_protocol::view::{AccountUsageState, UsageWindowKind};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let now = SystemTime::now();
    let offset = time::utc_offset();
    let reading = value.is_none_or(|view| {
        matches!(
            view.state,
            AccountUsageState::Unknown(_) | AccountUsageState::Loading
        )
    });
    let usage = value.and_then(|view| view.usage.as_ref());
    let mut head = div()
        .flex()
        .items_center()
        .gap_2()
        .child(super::agent_icon(provider, 18.))
        .child(
            div()
                .text_sm()
                .font_semibold()
                .child(format!("{provider:?}")),
        );
    if let Some(usage) = usage {
        if let Some(plan) = &usage.plan {
            head = head.child(
                div()
                    .text_xs()
                    .rounded_md()
                    .px_1()
                    .bg(cx.theme().list_hover)
                    .child(crate::host_settings_model::account_plan_label(
                        provider, plan,
                    )),
            );
        }
        let read = UNIX_EPOCH + Duration::from_millis(u64::try_from(usage.read_at_ms).unwrap_or(0));
        head = head.child(div().flex_1()).child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{} {}",
                    locale.text("Updated", "更新于"),
                    time::relative(now, read, offset, locale)
                )),
        );
    }
    let mut agent = div()
        .min_h(px(78.))
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .px(px(14.))
        .py(px(10.))
        .child(head);
    if reading && usage.is_none() {
        agent = agent.child(note(locale.text("Reading", "正在读取"), cx));
    }
    if let Some(usage) = usage {
        if !usage.plan_limits {
            agent = agent.child(note(
                locale.text(
                    "This login has no plan limits (an API key, for one).",
                    "当前登录方式没有套餐额度（例如使用 API key 登录）。",
                ),
                cx,
            ));
        }
        for limit in &usage.windows {
            let used = limit.used.percent().clamp(0., 100.);
            let title = match limit.kind {
                UsageWindowKind::FiveHour => locale.text("5-hour", "5 小时"),
                UsageWindowKind::Weekly => locale.text("Weekly", "每周"),
                _ => locale.text("Limit", "额度"),
            };
            let label = limit
                .scope
                .as_ref()
                .map(|scope| format!("{title} · {scope}"))
                .unwrap_or_else(|| title.to_owned());
            let color = if used >= 100. {
                cx.theme().danger
            } else if used >= 80. {
                cx.theme().warning
            } else {
                cx.theme().primary
            };
            let mut line = div()
                .flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .text_xs()
                .child(label)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(48.))
                        .h(px(6.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(cx.theme().border)
                        .child(div().h_full().w(relative(used as f32 / 100.)).bg(color)),
                )
                .child(format!("{used:.0}%"));
            if let Some(at) = limit.resets_at {
                line = line.child(div().text_color(cx.theme().muted_foreground).child(format!(
                    "{} {}",
                    locale.text("Resets", "重置于"),
                    time::reset_time(
                        now,
                        UNIX_EPOCH + Duration::from_secs(u64::try_from(at).unwrap_or(0)),
                        offset,
                        locale
                    )
                )));
            }
            agent = agent.child(line);
        }
    }
    if !reading && let Some(error) = value.and_then(|value| value.error.as_ref()) {
        let missing_runtime =
            crate::host_settings_model::usage_runtime_unavailable(provider, error);
        let message = if missing_runtime {
            locale
                .text(
                    "No usable CLI found on this Host. Install it or set its executable path.",
                    "这台主机上未找到可用的 CLI。请安装，或指定可执行文件路径。",
                )
                .to_owned()
        } else {
            format!(
                "{}{}",
                locale.text("Could not read usage: ", "读取失败："),
                error.message
            )
        };
        agent = agent.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(if missing_runtime {
                            cx.theme().muted_foreground
                        } else {
                            cx.theme().danger
                        })
                        .child(message),
                )
                .children(setup.filter(|_| missing_runtime || usage.is_none())),
        );
    }
    agent
}

pub(super) fn header(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    use gpui_kit::{
        assets::IconName,
        component::{
            Icon,
            menu::{DropdownMenu, PopupMenuItem},
        },
    };
    let state = &view.state;
    let locale = state.locale();
    let SettingsPage::Host(key) = state.settings_page() else {
        return div();
    };
    let Some(host) = crate::host_settings_model::hosts(state)
        .into_iter()
        .find(|host| host.key == key)
    else {
        return div();
    };
    let local = key == HostKey::Local;
    let connected = match &key {
        HostKey::Local => state.config.use_local_host,
        HostKey::Remote(id) => !state.remote_disconnected(id),
    };
    let action = match &key {
        HostKey::Local => DesktopAction::SetUseLocalHost(!connected),
        HostKey::Remote(id) if connected => DesktopAction::DisconnectRemote(id.clone()),
        HostKey::Remote(id) => DesktopAction::ConnectRemote(id.clone()),
    };
    let mut details = Vec::new();
    if let Some(id) = &host.id
        && let Some(route) = crate::ui_support::connection_of(state, id)
    {
        details.push(route);
    }
    if let Some(slot) = host.id.as_ref().and_then(|id| state.hosts.slot(id)) {
        let identity = &slot.client.welcome.identity;
        if let Some(os) = &identity.os_name {
            details.push(
                format!(
                    "{} {}",
                    os,
                    identity.os_version.as_deref().unwrap_or_default()
                )
                .trim()
                .into(),
            );
        }
        details.push(format!("Host {}", identity.service_version));
    }
    let mut title = div().flex().items_center().gap_2().child(
        div()
            .text_size(rems(22. / 16.))
            .font_semibold()
            .child(host.name.clone()),
    );
    let mut actions = div().flex().items_center().gap_2().child(action_button(
        "host-connect",
        if connected {
            locale.text("Disconnect", "断开")
        } else {
            locale.text("Connect", "连接")
        },
        true,
        action,
        cx,
    ));
    if let HostKey::Remote(id) = key {
        let rename_id = id.clone();
        let rename_name = host.name.clone();
        title = title.child(
            Button::new("rename-host")
                .small()
                .ghost()
                .icon(IconName::Pencil)
                .tooltip(locale.text(
                    "Rename: shown on this computer only",
                    "重命名：只在这台电脑上显示",
                ))
                .on_click(cx.listener(move |_, _, window, cx| {
                    rename_host(locale, rename_id.clone(), rename_name.clone(), window, cx)
                })),
        );
        if let Some(remote) = state
            .hosts
            .remotes()
            .iter()
            .find(|remote| remote.host_id == id.as_str())
        {
            let (address, relay) = crate::remote_hosts::route_text(remote);
            let owner = cx.weak_entity();
            let name = host.name;
            actions =
                actions.child(
                    Button::new("host-more")
                        .small()
                        .ghost()
                        .icon(IconName::Ellipsis)
                        .tooltip(locale.text("Connection and removal", "连接与移除"))
                        .dropdown_menu(move |menu, _, _| {
                            let owner_edit = owner.clone();
                            let edit_id = id.clone();
                            let address = address.clone();
                            let relay = relay.clone();
                            let owner_remove = owner.clone();
                            let remove_id = id.clone();
                            let name = name.clone();
                            menu.item(
                                PopupMenuItem::new(locale.text("Edit connection", "编辑连接"))
                                    .on_click(move |_, window, cx| {
                                        let _ = owner_edit.update(cx, |view, cx| {
                                            view.runtime_inputs.open_connection(
                                                edit_id.clone(),
                                                address.clone(),
                                                relay.clone(),
                                                window,
                                                cx,
                                            );
                                            view.dispatch(
                                                DesktopAction::DismissConnectionError,
                                                window,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(locale.text("Remove Host", "移除主机"))
                                    .on_click(move |_, window, cx| {
                                        let _ = owner_remove.update(cx, |_, cx| {
                                            let owner = cx.weak_entity();
                                            let id = remove_id.clone();
                                            let message = crate::host_settings_model::remove_note(
                                                locale, &name,
                                            );
                                            window.open_alert_dialog(cx, move |dialog, _, _| {
                                                let owner = owner.clone();
                                                let id = id.clone();
                                                settings_dialog(
                                                    dialog,
                                                    locale,
                                                    locale.text("Remove", "移除"),
                                                    ButtonVariant::Danger,
                                                )
                                                .title(locale.text("Remove Host?", "移除主机？"))
                                                .child(message.clone())
                                                .on_ok(move |_, window, cx| {
                                                    let _ = owner.update(cx, |view, cx| {
                                                        view.dispatch(
                                                            DesktopAction::ForgetRemoteHost(
                                                                id.clone(),
                                                            ),
                                                            window,
                                                            cx,
                                                        );
                                                        view.dispatch(
                                                            DesktopAction::OpenSettingsPage(
                                                                SettingsPage::Host(HostKey::Local),
                                                            ),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                    true
                                                })
                                            });
                                        });
                                    }),
                            )
                        }),
                );
        }
    }
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .size(px(40.))
                .rounded(px(10.))
                .bg(cx.theme().muted)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(if local {
                        IconName::Laptop
                    } else {
                        IconName::Server
                    })
                    .size(px(22.)),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(title)
                .when(!details.is_empty(), |header| {
                    header.child(note(details.join(" · "), cx))
                }),
        )
        .child(actions)
}

fn rename_host(
    locale: Locale,
    id: meerkat_protocol::view::HostId,
    name: String,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let owner = cx.weak_entity();
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let input = input.clone();
        let owner = owner.clone();
        let id = id.clone();
        settings_dialog(
            dialog,
            locale,
            locale.text("Save", "保存"),
            ButtonVariant::Primary,
        )
        .title(locale.text("Rename Host", "重命名主机"))
        .child(Input::new(&input))
        .child(locale.text(
            "Shown on this computer only. Leave blank to restore the computer name.",
            "只在这台电脑上显示，留空恢复为电脑名称。",
        ))
        .on_ok(move |_, window, cx| {
            let value: String = input
                .read(cx)
                .value()
                .chars()
                .take(crate::state::MAX_HOST_ALIAS_CHARS)
                .collect();
            let _ = owner.update(cx, |view, cx| {
                view.dispatch(DesktopAction::BeginHostRename(id.clone()), window, cx);
                view.dispatch(DesktopAction::EditHostAlias(value), window, cx);
                view.dispatch(DesktopAction::SaveHostAlias, window, cx);
            });
            true
        })
    });
}

/// Native fields keep their identity for each Host, so a queued blur from a previous
/// Host can never commit a draft to the Host selected afterwards.
pub(super) struct RuntimeInputs {
    paths: std::collections::BTreeMap<meerkat_protocol::view::HostId, RuntimeFields>,
    connections: std::collections::BTreeMap<meerkat_protocol::view::HostId, ConnectionFields>,
}
struct RuntimeFields {
    codex: Entity<InputState>,
    claude: Entity<InputState>,
    antigravity: Entity<InputState>,
    _subscriptions: [Subscription; 3],
}
impl RuntimeFields {
    fn input(&self, provider: Provider) -> &Entity<InputState> {
        match provider {
            Provider::Codex => &self.codex,
            Provider::Claude => &self.claude,
            Provider::Antigravity => &self.antigravity,
        }
    }
}
struct ConnectionFields {
    address: Entity<TextareaState>,
    relay: Entity<TextareaState>,
    _subscriptions: [Subscription; 2],
}
impl RuntimeInputs {
    pub(super) fn new(_window: &mut Window, _cx: &mut Context<Conversation>) -> Self {
        Self {
            paths: Default::default(),
            connections: Default::default(),
        }
    }
    pub(super) fn sync(
        &mut self,
        state: &crate::state::State,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        let Some(host) = state.settings_host_id() else {
            return;
        };
        let locale = state.locale();
        if let std::collections::btree_map::Entry::Vacant(entry) = self.paths.entry(host.clone()) {
            let codex = cx.new(|cx| {
                InputState::new(window, cx).default_value(state.runtime_path(Provider::Codex))
            });
            let claude = cx.new(|cx| {
                InputState::new(window, cx).default_value(state.runtime_path(Provider::Claude))
            });
            let antigravity = cx.new(|cx| {
                InputState::new(window, cx).default_value(state.runtime_path(Provider::Antigravity))
            });
            let subscriptions = [
                (Provider::Codex, &codex),
                (Provider::Claude, &claude),
                (Provider::Antigravity, &antigravity),
            ]
            .map(|(provider, input)| {
                let host = host.clone();
                cx.subscribe_in(input, window, move |view, input, event, window, cx| {
                    if view.state.settings_host_id().as_ref() != Some(&host)
                        || !view.state.settings_online()
                    {
                        return;
                    }
                    match event {
                        InputEvent::Change
                            if input.read(cx).value().as_str()
                                != view.state.runtime_path(provider) =>
                        {
                            view.dispatch(
                                DesktopAction::EditRuntimePath(
                                    provider,
                                    input.read(cx).value().to_string(),
                                ),
                                window,
                                cx,
                            )
                        }
                        InputEvent::Blur | InputEvent::PressEnter { .. } => {
                            view.dispatch(DesktopAction::RuntimePathLeft(provider), window, cx)
                        }
                        _ => {}
                    }
                })
            });
            entry.insert(RuntimeFields {
                codex,
                claude,
                antigravity,
                _subscriptions: subscriptions,
            });
        }
        if let Some(fields) = self.paths.get(&host) {
            for provider in [Provider::Codex, Provider::Claude, Provider::Antigravity] {
                let input = fields.input(provider);
                let value = state.runtime_path(provider);
                input.update(cx, |input, cx| {
                    if input.value().as_str() != value {
                        input.set_value(value, window, cx);
                    }
                    input.set_placeholder(locale.text("Automatic", "自动检测"), window, cx);
                });
            }
        }
        self.connections.retain(|id, _| {
            state
                .hosts
                .remotes()
                .iter()
                .any(|remote| remote.host_id == id.as_str())
        });
    }
    fn open_connection(
        &mut self,
        host: meerkat_protocol::view::HostId,
        address: String,
        relay: String,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) {
        let address = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(address)
                .auto_grow(2, 4)
        });
        let relay = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(relay)
                .auto_grow(2, 4)
        });
        let subscriptions =
            [&address, &relay].map(|input| cx.observe(input, |_, _, cx| cx.notify()));
        self.connections.insert(
            host,
            ConnectionFields {
                address,
                relay,
                _subscriptions: subscriptions,
            },
        );
    }
}

fn connection_editor(view: &Conversation, cx: &mut Context<Conversation>) -> Option<Div> {
    let SettingsPage::Host(HostKey::Remote(host)) = view.state.settings_page() else {
        return None;
    };
    let fields = view.runtime_inputs.connections.get(&host)?;
    let remote = view
        .state
        .hosts
        .remotes()
        .iter()
        .find(|remote| remote.host_id == host.as_str())?;
    let locale = view.state.locale();
    let (saved_address, saved_relay) = crate::remote_hosts::route_text(remote);
    let address = fields.address.read(cx).value().to_string();
    let relay = fields.relay.read(cx).value().to_string();
    let ready = (address.trim() != saved_address.trim() || relay.trim() != saved_relay.trim())
        && !(address.trim().is_empty() && relay.trim().is_empty());
    let cancel = host.clone();
    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .p_3()
        .child(
            row()
                .child(locale.text("Host address", "Host 地址"))
                .child(div().w(px(280.)).child(Textarea::new(&fields.address))),
        )
        .child(
            row()
                .child(
                    div()
                        .child(locale.text("Relay address", "中继地址"))
                        .child(note(
                            locale.text(
                                "Optional; empty connects directly only",
                                "可选；留空则只直连",
                            ),
                            cx,
                        )),
                )
                .child(div().w(px(280.)).child(Textarea::new(&fields.relay))),
        )
        .child(note(
            crate::host_settings_model::connection_note(locale),
            cx,
        ));
    if let Some((_, error)) = view
        .state
        .connection_error
        .as_ref()
        .filter(|(id, _)| *id == host)
    {
        body = body.child(
            div()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error.clone()),
        );
    }
    body = body.child(
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new("cancel-connection")
                    .small()
                    .outline()
                    .label(locale.text("Cancel", "取消"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.runtime_inputs.connections.remove(&cancel);
                        view.dispatch(DesktopAction::DismissConnectionError, window, cx);
                    })),
            )
            .child(
                Button::new("save-connection")
                    .small()
                    .primary()
                    .disabled(!ready)
                    .label(locale.text("Save and reconnect", "保存并重新连接"))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dispatch(
                            DesktopAction::SetRemoteConnection {
                                host_id: host.clone(),
                                address: address.clone(),
                                relay: relay.clone(),
                            },
                            window,
                            cx,
                        );
                        if view
                            .state
                            .connection_error
                            .as_ref()
                            .is_none_or(|(id, _)| *id != host)
                        {
                            view.runtime_inputs.connections.remove(&host);
                        }
                        cx.notify();
                    })),
            ),
    );
    Some(section(
        locale.text("Edit connection", "编辑连接"),
        vec![body],
        cx,
    ))
}
