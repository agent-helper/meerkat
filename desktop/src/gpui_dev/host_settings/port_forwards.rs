//! Remote Host loopback port forwarding section in Settings → Host → Overview (RM-001).

use super::{Conversation, DesktopAction, row, section};
use crate::hosts::HostSlot;
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Sizable, WindowExt,
        button::{Button, ButtonVariant, ButtonVariants},
        input::{Input, InputState},
    },
    *,
};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::HostId;

pub(super) fn render(
    view: &Conversation,
    host: Option<&HostSlot>,
    host_id: &HostId,
    online: bool,
    cx: &mut Context<Conversation>,
) -> AnyElement {
    let locale = view.state.locale();
    let forwards = host
        .map(|slot| slot.port_forwards.as_slice())
        .unwrap_or(&[]);
    let error = host.and_then(|slot| slot.port_forward_error.as_deref());
    let mut rows: Vec<Div> = Vec::new();

    if forwards.is_empty() {
        rows.push(
            div()
                .px_3()
                .py_2p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale.text(
                    "No active port forwards. Click a localhost link in a remote session or add a port below.",
                    "当前没有活跃的端口转发。在远程会话中点击 localhost 链接，或在下方手动添加端口。",
                )),
        );
    } else {
        for fwd in forwards {
            let remote_port = fwd.remote_port;
            let local_port = fwd.local_port;
            let open_url = format!("http://127.0.0.1:{local_port}");
            let stop_host = host_id.clone();
            let title = format!("127.0.0.1:{local_port} → localhost:{remote_port}");
            let subtitle = if fwd.remapped {
                Some(locale.text(
                    "Local port remapped because the remote port was in use; dev servers checking Host headers may reject requests.",
                    "本机同号端口已被占用，已自动改用临时端口；校验 Host 头的开发服务器可能会拒绝请求。",
                ))
            } else {
                None
            };
            let actions = div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    Button::new(SharedString::from(format!("pf-open-{remote_port}")))
                        .xsmall()
                        .outline()
                        .label(locale.text("Open", "打开"))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.dispatch(DesktopAction::OpenUrl(open_url.clone()), window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("pf-stop-{remote_port}")))
                        .xsmall()
                        .ghost()
                        .label(locale.text("Stop", "关闭"))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.dispatch(
                                DesktopAction::StopPortForward {
                                    host_id: stop_host.clone(),
                                    remote_port,
                                },
                                window,
                                cx,
                            );
                        })),
                );
            let mut left = div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().text_sm().child(title));
            if let Some(note) = subtitle {
                left = left.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(note),
                );
            }
            rows.push(row().child(left).child(actions));
        }
    }

    if let Some(err) = error {
        rows.push(
            div()
                .px_3()
                .py_1p5()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(err.to_owned()),
        );
    }

    let add_host = host_id.clone();
    let entity = cx.weak_entity();
    rows.push(
        div()
            .px_3()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text(
                        "Forward remote loopback port (127.0.0.1 / ::1 only)",
                        "转发远程回环端口（仅限 127.0.0.1 / ::1）",
                    )),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "pf-add-btn-{}",
                    host_id.as_str()
                )))
                .xsmall()
                .outline()
                .disabled(!online)
                .label(locale.text("Add port…", "添加端口…"))
                .on_click(move |_, window, cx| {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(locale.text("e.g. 3000", "例如 3000"))
                    });
                    let view = entity.clone();
                    let host_id = add_host.clone();
                    window.open_alert_dialog(cx, move |dialog, _, _| {
                        let view = view.clone();
                        let input = input.clone();
                        let host_id = host_id.clone();
                        super::settings_dialog(
                            dialog,
                            locale,
                            locale.text("Forward", "开始转发"),
                            ButtonVariant::Primary,
                        )
                        .title(div().text_size(rems(15. / 16.)).child(locale.text(
                            "Forward remote loopback port",
                            "转发远程回环端口",
                        )))
                        .child(Input::new(&input))
                        .child(locale.text(
                            "Listens only on local 127.0.0.1 and forwards through the encrypted peer tunnel to the remote Host's loopback port.",
                            "仅在本机 127.0.0.1 监听，经加密连接转发至远程主机的回环地址。",
                        ))
                        .on_ok(move |_, window, cx| {
                            let raw = input.read(cx).value().trim().to_owned();
                            let Ok(port) = raw.parse::<u16>() else {
                                return false;
                            };
                            if port == 0 {
                                return false;
                            }
                            let _ = view.update(cx, |view, cx| {
                                view.dispatch(
                                    DesktopAction::StartPortForward {
                                        host_id: host_id.clone(),
                                        remote_port: port,
                                    },
                                    window,
                                    cx,
                                );
                            });
                            true
                        })
                    });
                }),
            ),
    );

    section(
        match locale {
            Locale::English => "Port forwarding",
            Locale::Chinese => "端口转发",
        },
        rows,
        cx,
    )
    .into_any_element()
}
