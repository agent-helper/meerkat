use super::{
    Conversation, DesktopAction,
    host_settings::{confirm_action, settings_dialog},
};
use crate::state::PairingShown;
use gpui_kit::{
    base::StyledExt,
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};

pub(super) fn render(
    view: &Conversation,
    local: bool,
    cx: &mut Context<Conversation>,
) -> impl IntoElement {
    let locale = view.state.locale();
    let online = view.state.settings_online();
    let owner = view
        .state
        .settings_slot()
        .is_some_and(|slot| slot.client.role() == meerkat_protocol::view::DeviceRole::Owner);
    let listening = view
        .state
        .remote_status()
        .and_then(|s| s.peer.as_ref())
        .is_some_and(|p| p.state == meerkat_protocol::view::ListenerState::Listening);
    let own_id = view
        .state
        .settings_host_id()
        .filter(|_| !local)
        .and_then(|id| {
            view.state
                .hosts
                .remotes()
                .iter()
                .find(|remote| remote.host_id == id.as_str())
                .map(|remote| remote.device_id.as_str())
        });
    let label = if local {
        locale
            .text(
                "Allow remote control of this computer",
                "允许远程控制这台电脑",
            )
            .to_owned()
    } else {
        let name = view
            .state
            .settings_host_id()
            .map(|id| view.state.host_name(&id))
            .unwrap_or_default();
        format!(
            "{} {name}",
            locale.text("Allow remote control of", "允许远程控制")
        )
    };
    let hint = if local && !view.state.remote_enabled() {
        locale.text(
            "Enable remote control to pair a device.",
            "开启远程控制后即可配对设备。",
        )
    } else if local && !listening {
        locale.text(
            "Check the connection settings below to enable pairing.",
            "请检查下方的连接设置，监听成功后即可配对。",
        )
    } else if local {
        locale.text(
            "Remote devices can control this computer once paired",
            "远程设备配对后可以控制这台电脑",
        )
    } else {
        locale.text("Can only be changed on that Host", "只能在那台主机上修改")
    };
    let toggle_row = super::settings::row()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .child(label.clone())
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(hint),
                ),
        )
        .child(
            Switch::new("remote-enabled")
                .small()
                .accessibility_label(label)
                .checked(!local || view.state.remote_enabled())
                .disabled(!local || !online || !owner)
                .on_change(cx.listener(|view, enabled: &bool, window, cx| {
                    view.dispatch(DesktopAction::SetRemoteEnabled(*enabled), window, cx);
                })),
        );
    let mut panel = super::settings::card(cx).child(toggle_row);
    if let Some(problem) = view
        .state
        .remote_page
        .enabling
        .and_then(|(_, ticket)| view.state.asked(ticket))
        .and_then(|asked| crate::operation_text::problem(&asked, locale))
    {
        panel = panel.child(div().text_color(cx.theme().danger).child(problem));
    }
    let outer = div().flex().flex_col().gap_4().child(panel);
    let heading = div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .child(locale.text("Paired remote devices", "已配对的远程设备")),
        )
        .child(
            Button::new("start-device-pairing")
                .self_end()
                .small()
                .outline()
                .disabled(!online || !owner || view.state.pairing() || !listening)
                .label(locale.text("Pair a remote device", "配对远程设备"))
                .on_click(cx.listener(|view, _, window, cx| {
                    view.dispatch(DesktopAction::StartPairing, window, cx);
                    open_pairing(
                        view.state.settings_host_id(),
                        view.state.locale(),
                        window,
                        cx,
                    );
                })),
        );
    let outer = outer.child(heading);
    let mut panel = super::settings::card(cx).p_3().gap_2();
    if let Some(error) = view.state.remote_page.pairing_ended() {
        panel = panel.child(div().text_color(cx.theme().danger).child(format!(
            "{}{}",
            locale.text("Pairing failed: ", "配对失败："),
            error.message
        )));
    }
    if let Some(problem) = view
        .state
        .remote_page
        .asked
        .and_then(|t| view.state.asked(t))
        .and_then(|asked| crate::operation_text::problem(&asked, locale))
    {
        panel = panel.child(div().text_color(cx.theme().danger).child(problem));
    }
    if let Some(problem) = view
        .state
        .pairing_problem()
        .and_then(|asked| crate::operation_text::problem(&asked, locale))
    {
        panel = panel.child(div().text_color(cx.theme().danger).child(problem));
    }
    if let Some(error) = view
        .state
        .remote_status()
        .and_then(|s| s.last_error.as_ref())
        .filter(|e| {
            !(e.code == "pairing_not_saved" && view.state.remote_page.pairing_ended().is_some())
        })
    {
        panel = panel.child(
            div()
                .text_color(cx.theme().danger)
                .child(crate::operation_text::failure(error, locale)),
        );
    }
    let current_connection = view.state.settings_slot().is_some_and(|slot| {
        matches!(
            slot.connection_state,
            meerkat_client::ConnectionState::Connected
                | meerkat_client::ConnectionState::Reconnecting
        )
    });
    if !local && current_connection {
        let own = view
            .state
            .devices()
            .and_then(|page| page.devices.iter().find(|d| Some(d.id.as_str()) == own_id));
        let name = own
            .and_then(|d| d.display_name.as_deref().or(Some(d.name.as_str())))
            .filter(|s| !s.trim().is_empty());
        let title = name.map_or_else(
            || locale.text("This computer", "这台电脑").to_owned(),
            |name| format!("{} · {name}", locale.text("This computer", "这台电脑")),
        );
        let route = view
            .state
            .settings_host_id()
            .and_then(|id| crate::ui_support::connection_of(&view.state, &id))
            .unwrap_or_default();
        panel = panel.child(
            div().child(title).child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} · {route}",
                        locale.text("Current connection", "当前连接")
                    )),
            ),
        );
    }
    if let Some(page) = view.state.devices() {
        panel = panel.when_some(page.error.as_ref(), |panel, error| {
            panel.child(
                div()
                    .text_color(cx.theme().danger)
                    .child(error.message.clone()),
            )
        });
        if page.error.is_some() {
            return outer.child(panel).child(connection_settings(view, cx));
        }
        if page.devices.is_empty() && local {
            panel =
                panel.child(locale.text("No paired remote devices yet", "还没有配对的远程设备"));
        }
        for (index, device) in page
            .devices
            .iter()
            .filter(|device| Some(device.id.as_str()) != own_id)
            .enumerate()
        {
            let id = device.id.clone();
            let rename = id.clone();
            let rename_host = view.state.settings_host_id();
            let (label, details) = device_details(device, locale);
            let alias = device.display_name.clone().unwrap_or_default();
            panel = panel.child(
                div()
                    .id(SharedString::from(id.clone()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(index > 0 || (!local && current_connection), |row| {
                        row.border_t_1().border_color(cx.theme().border).pt_2()
                    })
                    .child(
                        div().flex_1().min_w_0().child(label).child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(details),
                        ),
                    )
                    .child(
                        Button::new("rename")
                            .outline()
                            .disabled(!online || !owner || view.state.device_rename_pending())
                            .label(locale.text("Rename", "重命名"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .default_value(alias.clone())
                                        .validate(|text, _| text.chars().count() <= 64)
                                });
                                let view = cx.weak_entity();
                                let id = rename.clone();
                                let rename_host = rename_host.clone();
                                window.open_alert_dialog(cx, move |dialog, _, _| {
                                    let view = view.clone();
                                    let input = input.clone();
                                    let id = id.clone();
                                    let rename_host = rename_host.clone();
                                    settings_dialog(
                                        dialog,
                                        locale,
                                        locale.text("Save", "保存"),
                                        gpui_kit::component::button::ButtonVariant::Primary,
                                    )
                                    .title(
                                        div()
                                            .text_size(rems(15. / 16.))
                                            .child(locale.text("Rename device", "重命名设备")),
                                    )
                                    .child(Input::new(&input))
                                    .child(locale.text(
                                        "Leave blank for the default name (up to 64 characters).",
                                        "留空恢复默认名称（最多 64 个字符）。",
                                    ))
                                    .on_ok(
                                        move |_, window, cx| {
                                            let text = input.read(cx).value().to_string();
                                            let _ = view.update(cx, |view, cx| {
                                                if view.state.settings_host_id() != rename_host
                                                    || !view.state.settings_online()
                                                {
                                                    return;
                                                }
                                                view.state.apply(DesktopAction::BeginDeviceRename(
                                                    id.clone(),
                                                ));
                                                view.state
                                                    .apply(DesktopAction::EditDeviceName(text));
                                                view.dispatch(
                                                    DesktopAction::SaveDeviceName,
                                                    window,
                                                    cx,
                                                );
                                            });
                                            true
                                        },
                                    )
                                });
                            })),
                    )
                    .child(
                        Button::new("revoke")
                            .danger()
                            .disabled(!online || !owner)
                            .label(locale.text("Revoke", "撤销访问"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                confirm_action(
                                    view,
                                    locale.text(
                                        "Revoke access for this device?",
                                        "撤销此设备的访问权限？",
                                    ),
                                    locale.text("Revoke", "撤销"),
                                    DesktopAction::RevokeDevice(id.clone()),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        }
    }
    outer.child(panel).child(connection_settings(view, cx))
}

fn device_details(
    device: &meerkat_protocol::view::ManagedDevice,
    locale: meerkat_presentation::language::Locale,
) -> (String, String) {
    use meerkat_presentation::time::{local_date, utc_offset};
    use std::time::{Duration, UNIX_EPOCH};
    let offset = utc_offset();
    let model = [device.model.as_str(), device.name.as_str()]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or(locale.text("Device", "设备"));
    let fingerprint = meerkat_presentation::devices::short_fingerprint(&device.public_key)
        .unwrap_or_else(|| locale.text("ID unavailable", "编号不可用").into());
    let automatic = format!("{model} · {fingerprint}");
    let name = device
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&automatic)
        .to_owned();
    let date = local_date(UNIX_EPOCH + Duration::from_secs(device.paired_at), offset);
    let paired = format!("{} {date}", locale.text("Paired", "配对于"));
    let last = device
        .last_connected_at
        .map(|seconds| {
            let date = local_date(UNIX_EPOCH + Duration::from_secs(seconds), offset);
            let time = (seconds as i64 + offset).rem_euclid(86400);
            format!(
                "{} {date} {:02}:{:02}",
                locale.text("Last connected", "最后连接"),
                time / 3600,
                time % 3600 / 60
            )
        })
        .unwrap_or_else(|| {
            locale
                .text("Last connected: no record", "最后连接：暂无记录")
                .into()
        });
    let details = if name == automatic {
        format!("{paired}\n{last}")
    } else {
        format!("{automatic} · {paired}\n{last}")
    };
    (name, details)
}

fn connection_settings(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    use gpui_kit::assets::IconName;
    let state = &view.state;
    let locale = state.locale();
    let setup_needed = state
        .host_settings_saved()
        .is_some_and(|s| s.peer_connectivity.is_none());
    let failed = state
        .remote_status()
        .and_then(|s| s.peer.as_ref())
        .is_some_and(|p| p.state == meerkat_protocol::view::ListenerState::Failed);
    let expanded = state
        .remote_page
        .connection_settings_expanded
        .unwrap_or(failed || (state.remote_enabled() && setup_needed));
    let label = locale.text("Connection settings", "连接设置");
    let changed = state.peer_settings_changed();
    let saving = state
        .remote_page
        .peer_saving
        .and_then(|ticket| state.asked(ticket))
        .is_some_and(|asked| asked.waiting());
    let header = div()
        .flex()
        .items_center()
        .gap_2()
        .p_2()
        .child(
            Button::new("expand-connection-settings")
                .ghost()
                .flex_1()
                .min_w_0()
                .justify_start()
                .icon(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .label(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.dispatch(
                        DesktopAction::ExpandConnectionSettings(!expanded),
                        window,
                        cx,
                    )
                })),
        )
        .when(changed && !saving, |row| {
            row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text("Unsaved changes", "有未保存的更改")),
            )
        })
        .when(expanded, |row| {
            row.child(
                Button::new("save-peer")
                    .small()
                    .primary()
                    .disabled(!state.settings_online() || saving || !(setup_needed || changed))
                    .label(if saving {
                        locale.text("Saving…", "保存中…")
                    } else {
                        locale.text("Save connection settings", "保存连接设置")
                    })
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.dispatch(DesktopAction::SavePeer, window, cx)
                    })),
            )
        });
    super::settings::card(cx)
        .child(header)
        .when(expanded, |panel| {
            panel.child(peer_settings(view, saving, cx))
        })
}

fn peer_settings(view: &Conversation, saving: bool, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let online = view.state.settings_online();
    let draft = view.state.peer_shown();
    let border = cx.theme().border;
    let settings_row = || super::settings::row().border_t_1().border_color(border);
    let field = |label: &'static str, detail: &'static str, input: AnyElement| {
        settings_row()
            .items_start()
            .gap_4()
            .child(
                div().flex_1().min_w_0().child(label).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                ),
            )
            .child(div().w_64().max_w(relative(0.52)).min_w_0().child(input))
    };
    let peer = view.state.remote_status().and_then(|s| s.peer.as_ref());
    let mut bind = div().flex().flex_col().items_start().gap_1().child(
        Input::new(&view.peer_inputs.bind)
            .w_full()
            .disabled(!online),
    );
    if let Some(peer) = peer {
        use meerkat_protocol::view::ListenerState;
        let detail = match peer.state {
            ListenerState::Listening => format!(
                "{}  {}",
                locale.text("Currently listening", "当前监听"),
                peer.bound_address.as_deref().unwrap_or_default()
            ),
            ListenerState::Failed => peer
                .error
                .as_ref()
                .map(|error| {
                    if error.code == "peer_setup_required"
                        || (error.code == "peer_listen_failed"
                            && error.message.starts_with("peer_setup_required:"))
                    {
                        locale
                            .text(
                                "Save the connection settings to pair remote devices.",
                                "保存连接设置后，即可配对远程设备。",
                            )
                            .to_owned()
                    } else {
                        crate::operation_text::failure(error, locale)
                    }
                })
                .unwrap_or_else(|| {
                    locale
                        .text("Could not start remote connections.", "无法启动远程连接。")
                        .into()
                }),
            _ => locale.text("Listener off", "监听已关闭").into(),
        };
        bind = bind.child(
            div()
                .text_xs()
                .text_color(if peer.state == ListenerState::Failed {
                    cx.theme().danger
                } else {
                    cx.theme().muted_foreground
                })
                .child(detail),
        );
        if peer.state == ListenerState::Failed
            && view
                .state
                .host_settings_saved()
                .is_some_and(|s| s.peer_connectivity.is_some())
        {
            bind = bind.child(
                Button::new("retry-peer")
                    .small()
                    .outline()
                    .disabled(!online || saving)
                    .label(locale.text("Retry saved settings", "按已保存设置重试"))
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.dispatch(DesktopAction::RetryPeer, window, cx)
                    })),
            );
        }
    }
    let mut panel = div()
        .flex()
        .flex_col()
        .text_sm()
        .child(field(
            locale.text("UDP bind", "UDP 监听地址"),
            locale.text(
                "IP literal; port 0 chooses a free port",
                "IP 字面值；端口 0 自动分配",
            ),
            bind.into_any_element(),
        ))
        .child(field(
            locale.text("External addresses", "外部地址"),
            locale.text("One per line, with UDP port", "每行一个，须带 UDP 端口"),
            Textarea::new(&view.peer_inputs.addresses)
                .disabled(!online)
                .into_any_element(),
        ))
        .child(field(
            locale.text("Private relay URLs", "私有中继地址"),
            locale.text(
                "One HTTPS root URL per line, optionally followed by a public QAD UDP port",
                "每行一个 HTTPS 根地址，可在空格后填写公网 QAD UDP 端口",
            ),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(Textarea::new(&view.peer_inputs.relays).disabled(!online))
                .when_some(peer.filter(|p| !p.relay_urls.is_empty()), |col, p| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!(
                                "{}  {}",
                                locale.text("Current relays", "当前中继"),
                                p.relay_urls.join(", ")
                            )),
                    )
                })
                .into_any_element(),
        ))
        .child(
            settings_row()
                .child(
                    div()
                        .flex_1()
                        .child(locale.text("Automatic port mapping", "自动端口映射"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text(
                                    "Off by default; allows requesting a router mapping",
                                    "默认关闭；开启后允许请求路由器端口映射",
                                )),
                        ),
                )
                .child(
                    Switch::new("peer-port-mapping")
                        .checked(draft.automatic_port_mapping)
                        .disabled(!online)
                        .on_change(cx.listener(|view, enabled: &bool, window, cx| {
                            let mut draft = view.state.peer_shown();
                            draft.automatic_port_mapping = *enabled;
                            view.dispatch(DesktopAction::EditPeer(draft), window, cx);
                        })),
                ),
        );
    if let Some(id) = peer
        .and_then(|peer| <&[u8; 32]>::try_from(peer.endpoint_id.as_slice()).ok())
        .and_then(|bytes| meerkat_connectivity::EndpointId::from_bytes(bytes).ok())
    {
        let id = id.to_string();
        panel = panel.child(
            settings_row()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .child(format!("EndpointId · {id}")),
                )
                .child(
                    Button::new("copy-endpoint")
                        .small()
                        .outline()
                        .label(locale.text("Copy EndpointId", "复制 EndpointId"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(id.clone()))
                        }),
                ),
        );
    }
    for error in [
        view.state.remote_page.peer_error.clone(),
        view.state
            .remote_page
            .peer_saving
            .and_then(|t| view.state.asked(t))
            .and_then(|asked| crate::operation_text::problem(&asked, locale)),
    ]
    .into_iter()
    .flatten()
    {
        panel = panel.child(div().text_color(cx.theme().danger).child(error));
    }
    div().flex().flex_col().gap_2().child(panel)
        .child(div().px_3().pb_3().text_xs().text_color(cx.theme().muted_foreground).child(locale.text("Leave both address fields blank to use LAN and any built-in relay. Set an address or relay to use your own routes. Private relay operators must authorize each client's EndpointId before pairing; invitations do not grant relay access.", "两个地址栏留空时使用局域网和随包提供的中继（如有）。填写地址可改用自托管路由。私有中继运营者须在配对前允许客户端 EndpointId；邀请本身不授予中继访问权。")))
}

/// The dialog retains its QR texture and its single countdown wakeup. Dropping or
/// closing the dialog cancels that wakeup; the settings page never polls.
struct PairingDialog {
    host: Option<meerkat_protocol::view::HostId>,
    owner: WeakEntity<Conversation>,
    qr: Option<(String, std::sync::Arc<RenderImage>)>,
    tick: Option<Task<()>>,
}

fn open_pairing(
    host: Option<meerkat_protocol::view::HostId>,
    locale: meerkat_presentation::language::Locale,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) {
    let owner = cx.entity();
    let dismissed = owner.downgrade();
    let form = cx.new(|cx| {
        let watched_host = host.clone();
        cx.observe_in(
            &owner,
            window,
            move |form: &mut PairingDialog, owner, window, cx| {
                if owner.read(cx).state.settings_host_id() != watched_host
                    || !owner.read(cx).state.settings_online()
                    || !owner.read(cx).state.pairing_open()
                {
                    form.tick = None;
                    window.close_dialog(cx);
                } else {
                    form.schedule_tick(cx);
                    cx.notify();
                }
            },
        )
        .detach();
        PairingDialog {
            host: host.clone(),
            owner: owner.downgrade(),
            qr: None,
            tick: None,
        }
    });
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let dismissed = dismissed.clone();
        let host = host.clone();
        dialog
            .centered()
            .close_button(false)
            .title(locale.text("Pair a remote device", "配对远程设备"))
            .child(form.clone())
            .footer(div())
            .on_close(move |_, window, cx| {
                let dismissed = dismissed.clone();
                let host = host.clone();
                window.defer(cx, move |window, cx| {
                    let _ = dismissed.update(cx, |view, cx| {
                        if view.state.settings_host_id() == host {
                            view.dispatch(DesktopAction::ClosePairing, window, cx);
                        }
                    });
                });
            })
    });
}

impl PairingDialog {
    fn schedule_tick(&mut self, cx: &mut Context<Self>) {
        self.tick = None;
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let Some(PairingShown::Showing { expires_at_ms, .. }) =
            owner.read(cx).state.pairing_shown()
        else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let left = expires_at_ms.saturating_sub(now);
        if left <= 0 {
            return;
        }
        let delay = std::time::Duration::from_millis((left as u64 % 1000) + 1);
        let timer = cx.background_executor().timer(delay);
        self.tick = Some(cx.spawn(async move |form, cx| {
            timer.await;
            let _ = form.update(cx, |form, cx| {
                form.schedule_tick(cx);
                cx.notify();
            });
        }));
    }
}

impl Render for PairingDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let host = self.host.clone();
        if owner.read(cx).state.settings_host_id() != host {
            return div();
        }
        let locale = owner.read(cx).state.locale();
        let shown = owner.read(cx).state.pairing_shown();
        let done = matches!(shown, Some(PairingShown::Paired { .. }));
        let muted = cx.theme().muted_foreground;
        let mut panel = div().w_full().flex().flex_col().items_center().gap_3();
        let footer = div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .mt_1()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border);
        #[cfg(debug_assertions)]
        let mut footer = footer;
        match shown {
            Some(PairingShown::Showing { url, expires_at_ms }) => {
                panel = panel.child(
                    div()
                        .w_full()
                        .text_sm()
                        .text_color(muted)
                        .child(locale.text(
                            "Open the Meerkat app on the remote device and scan the code below.",
                            "在远程设备上打开 Meerkat App，扫描下方二维码。",
                        )),
                );
                if self.qr.as_ref().is_none_or(|(cached, _)| cached != &url) {
                    self.qr = pairing_qr(&url).map(|image| (url.clone(), image));
                }
                if let Some((_, image)) = &self.qr {
                    // The code uses whole raster modules and a four-module quiet zone.
                    panel = panel.child(img(image.clone()).w_64().h_64());
                } else {
                    panel =
                        panel.child(locale.text("Couldn't draw the QR code.", "无法生成二维码。"));
                }
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64;
                let seconds = (expires_at_ms.saturating_sub(now).max(0) as u64).div_ceil(1000);
                let refresh = if seconds == 0 {
                    locale
                        .text("Refreshing QR code…", "正在刷新二维码…")
                        .to_owned()
                } else {
                    let remaining = format!("{}:{:02}", seconds / 60, seconds % 60);
                    if locale == meerkat_presentation::language::Locale::English {
                        format!("Refreshes automatically in {remaining}")
                    } else {
                        format!("{remaining} 后自动刷新")
                    }
                };
                panel = panel.child(div().text_xs().text_color(muted).child(refresh));
                #[cfg(debug_assertions)]
                {
                    footer = footer.child(
                        Button::new("copy-device-pairing")
                            .small()
                            .ghost()
                            .disabled(seconds == 0)
                            .label(locale.text("Copy pairing link", "复制配对链接"))
                            .on_click(move |_, _, cx| {
                                let now = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_millis() as i64;
                                if now < expires_at_ms {
                                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                }
                            }),
                    );
                }
            }
            Some(PairingShown::Paired { name, model }) => {
                let device = if name.trim().is_empty() {
                    model.as_str()
                } else {
                    name.as_str()
                };
                let success = cx.theme().success;
                panel = panel.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_3()
                        .py_3()
                        .child(
                            div()
                                .flex_none()
                                .size_10()
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(success.opacity(0.12))
                                .text_color(success)
                                .child(
                                    gpui_kit::component::Icon::new(
                                        gpui_kit::assets::IconName::Check,
                                    )
                                    .size(px(22.)),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_semibold()
                                        .child(locale.text("Pairing successful", "配对成功")),
                                )
                                .when(!device.is_empty(), |col| {
                                    col.child(div().text_sm().child(device.to_owned()))
                                })
                                .when(!model.trim().is_empty() && model != device, |col| {
                                    col.child(div().text_xs().text_color(muted).child(model))
                                }),
                        ),
                );
            }
            None => {
                panel = panel.child(locale.text("Waiting for pairing", "正在等待配对"));
            }
        }
        panel.child(
            footer.child(div().flex_1()).child(
                Button::new("close-device-pairing")
                    .map(|button| {
                        if done {
                            button.primary()
                        } else {
                            button.outline()
                        }
                    })
                    .label(if done {
                        locale.text("Done", "完成")
                    } else {
                        locale.text("Cancel", "取消")
                    })
                    .on_click(move |_, window, cx| {
                        owner.update(cx, |view, cx| {
                            if view.state.settings_host_id() == host {
                                view.dispatch(DesktopAction::ClosePairing, window, cx);
                            }
                        });
                        window.close_dialog(cx);
                    }),
            ),
        )
    }
}

fn pairing_qr(url: &str) -> Option<std::sync::Arc<RenderImage>> {
    let code =
        qrcode::QrCode::with_error_correction_level(url.as_bytes(), qrcode::EcLevel::M).ok()?;
    let modules = code.width();
    let side = modules + 8;
    let scale = 512_usize.div_ceil(side);
    let mut pixels = image::RgbaImage::from_pixel(
        (side * scale) as u32,
        (side * scale) as u32,
        image::Rgba([255, 255, 255, 255]),
    );
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == qrcode::Color::Dark {
            let x = (index % modules + 4) * scale;
            let y = (index / modules + 4) * scale;
            for y in y..y + scale {
                for x in x..x + scale {
                    pixels.put_pixel(x as u32, y as u32, image::Rgba([0, 0, 0, 255]));
                }
            }
        }
    }
    Some(std::sync::Arc::new(RenderImage::new([image::Frame::new(
        pixels,
    )])))
}

/// Inputs retain focus/selection; the Host-scoped State draft remains the source of truth.
/// Programmatic input events are ignored when they already match that draft.
pub(super) struct PeerInputs {
    bind: Entity<InputState>,
    addresses: Entity<TextareaState>,
    relays: Entity<TextareaState>,
    _events: [Subscription; 3],
}

impl PeerInputs {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Conversation>) -> Self {
        let bind = cx.new(|cx| InputState::new(window, cx));
        let addresses = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("host.example:47616")
                .auto_grow(2, 5)
        });
        let relays = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("https://relay.example/ 50555")
                .auto_grow(2, 5)
        });
        let bind_event = cx.subscribe_in(&bind, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                Self::edited(view, window, cx);
            }
        });
        let addresses_event = cx.subscribe_in(&addresses, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                Self::edited(view, window, cx);
            }
        });
        let relays_event = cx.subscribe_in(&relays, window, |view, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                Self::edited(view, window, cx);
            }
        });
        Self {
            bind,
            addresses,
            relays,
            _events: [bind_event, addresses_event, relays_event],
        }
    }

    fn edited(view: &mut Conversation, window: &mut Window, cx: &mut Context<Conversation>) {
        if !view.state.settings_online() {
            return;
        }
        let current = view.state.peer_shown();
        let draft = crate::state::PeerDraft {
            bind_address: view.peer_inputs.bind.read(cx).value().to_string(),
            addresses: view.peer_inputs.addresses.read(cx).value().to_string(),
            relays: view.peer_inputs.relays.read(cx).value().to_string(),
            automatic_port_mapping: current.automatic_port_mapping,
        };
        if draft != current {
            view.dispatch(DesktopAction::EditPeer(draft), window, cx);
        }
    }

    pub(super) fn sync(&self, state: &crate::state::State, window: &mut Window, cx: &mut App) {
        // peer_shown prefers the unsaved draft, so incoming saved snapshots never
        // overwrite an in-progress edit. A Host switch resets it in State.
        let draft = state.peer_shown();
        if self.bind.read(cx).value().as_str() != draft.bind_address {
            self.bind.update(cx, |input, cx| {
                input.set_value(draft.bind_address, window, cx)
            });
        }
        for (input, value) in [
            (&self.addresses, draft.addresses),
            (&self.relays, draft.relays),
        ] {
            if input.read(cx).value().as_str() != value {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{device_details, pairing_qr};
    use meerkat_presentation::language::Locale;
    use meerkat_protocol::view::{DeviceRole, ManagedDevice, ManagedDeviceKind};

    #[test]
    fn aliases_keep_the_device_fingerprint_and_connection_history_visible() {
        let mut device = ManagedDevice {
            id: "device".into(),
            name: "Phone".into(),
            display_name: Some("  Travel phone  ".into()),
            model: "iPhone".into(),
            public_key: "aGVsbG8".into(),
            role: DeviceRole::Controller,
            kind: ManagedDeviceKind::Mobile,
            paired_at: 1_700_000_000,
            last_connected_at: None,
        };
        let (title, details) = device_details(&device, Locale::English);
        assert_eq!(title, "Travel phone");
        assert!(details.contains("iPhone · 2CF24D"));
        assert!(details.contains("Last connected: no record"));
        device.display_name = Some("  ".into());
        device.last_connected_at = Some(1_700_000_000);
        let (title, details) = device_details(&device, Locale::English);
        assert_eq!(title, "iPhone · 2CF24D");
        assert!(details.contains("Last connected "));
        assert!(!details.contains("no record"));
        assert!(
            !details.contains("2CF24D"),
            "default title already carries identity"
        );
    }

    #[test]
    fn oversized_pairing_payload_does_not_panic_or_show_a_wrong_code() {
        assert!(pairing_qr(&"x".repeat(10_000)).is_none());
        assert!(pairing_qr("meerkat://pair/test").is_some());
    }
}
