use super::{
    Conversation, DesktopAction, monospace_font,
    settings::{row, section},
};
use crate::state::monitor::{format_bytes, format_cpu_percent, format_uptime};
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{
        ActiveTheme, Icon, Sizable,
        button::{Button, ButtonVariants},
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_client::HostRoute;
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::HostMetricsView;

/// Centered Status Monitor modal overlay showing Desktop itself and every configured Host.
pub(super) fn panel(view: &Conversation, cx: &mut Context<Conversation>) -> impl IntoElement {
    let locale = view.state.locale();
    let hosts = view.state.used_hosts();
    let (connected_hosts, open_tabs, open_panes) = view.state.desktop_monitor_counts();
    let desktop_metrics = view.state.monitor.desktop;

    let mut host_cards = div().flex().flex_col().gap_3();
    for host in hosts {
        let key_id = host
            .id
            .as_ref()
            .map(|id| id.as_str().to_string())
            .unwrap_or_else(|| format!("host-{}", host.name));
        let card_id = SharedString::from(format!("status-monitor-host-{key_id}"));
        let local = matches!(host.key, crate::state::HostKey::Local);
        let online = host.status.is_none();
        let slot = host.id.as_ref().and_then(|id| view.state.hosts.slot(id));
        let route_label = if local {
            locale.text("Local · IPC", "本机 · IPC")
        } else {
            match slot.and_then(|s| s.machine.as_ref()).map(|m| &m.route) {
                Some(HostRoute::Direct(_)) => locale.text("Remote · Direct", "远程 · 直连"),
                Some(HostRoute::Relay(_)) => locale.text("Remote · Relay", "远程 · 中继"),
                _ => locale.text("Remote", "远程"),
            }
        };
        let os_label = slot.and_then(|s| {
            let id = &s.client.welcome.identity;
            match (&id.os_name, &id.os_version) {
                (Some(name), Some(ver)) => Some(format!("{name} {ver}")),
                (Some(name), None) => Some(name.clone()),
                _ => None,
            }
        });
        let supported = slot.is_some_and(|s| s.client.welcome.capabilities.host_metrics);
        let metrics_state = slot.map(|s| &s.host_metrics);

        let mut header = div().flex().items_center().justify_between().gap_2().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    Icon::new(if local {
                        IconName::Laptop
                    } else {
                        IconName::Server
                    })
                    .size(px(15.))
                    .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .child(host.name.clone()),
                )
                .child(pill(route_label, cx))
                .when_some(os_label, |row, os| row.child(pill(os, cx))),
        );
        header = header.child(
            div()
                .text_xs()
                .text_color(if online {
                    cx.theme().success
                } else {
                    cx.theme().muted_foreground
                })
                .child(if online {
                    locale.text("Connected", "已连接")
                } else {
                    locale.text("Offline", "未连接")
                }),
        );

        let mut card = surface_card(card_id, cx).child(header);
        if !online {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text(
                        "Connect to this Host to inspect its resource usage.",
                        "连接此主机后可查看资源使用情况。",
                    )),
            );
        } else if !supported {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text(
                        "This Host version does not support resource metrics.",
                        "当前 Host 版本不支持资源监控。",
                    )),
            );
        } else if let Some(metrics) = metrics_state.and_then(|m| m.latest) {
            card = card.child(host_metrics_body(metrics, locale, cx));
            if let Some(error) = metrics_state.and_then(|m| m.error.as_ref()) {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error.clone()),
                );
            }
        } else if let Some(error) = metrics_state.and_then(|m| m.error.as_ref()) {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            );
        } else {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text("Sampling…", "正在采样…")),
            );
        }

        host_cards = host_cards.child(card);
    }

    let desktop_card = {
        let mut card = surface_card("status-monitor-desktop", cx).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(IconName::Laptop)
                                .size(px(15.))
                                .text_color(cx.theme().primary),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child("Meerkat Desktop"),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(match locale {
                            Locale::Chinese => format!(
                                "{connected_hosts} 台主机 · {open_tabs} 个标签 · {open_panes} 个分屏"
                            ),
                            Locale::English => format!(
                                "{connected_hosts} hosts · {open_tabs} tabs · {open_panes} panes"
                            ),
                        }),
                ),
        );
        if let Some(metrics) = desktop_metrics {
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(metric_stat(
                        locale.text("CPU", "CPU"),
                        format_cpu_percent(metrics.process.cpu_percent_x10),
                        cx,
                    ))
                    .child(metric_stat(
                        locale.text("Memory", "内存"),
                        format_bytes(metrics.process.memory_bytes),
                        cx,
                    ))
                    .child(metric_stat(
                        locale.text("Uptime", "运行时长"),
                        format_uptime(metrics.process.uptime_secs),
                        cx,
                    ))
                    .child(metric_stat("PID", metrics.process.pid.to_string(), cx)),
            );
        } else {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "{} · PID {}",
                        locale.text("Sampling…", "正在采样…"),
                        std::process::id()
                    )),
            );
        }
        card
    };

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .px_4()
        .py_3()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Activity)
                        .size(px(16.))
                        .text_color(cx.theme().foreground),
                )
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(locale.text("Status Monitor", "状态监控")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale.text("Updates every 2s", "每 2 秒刷新")),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    Button::new("status-monitor-refresh")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .tooltip(locale.text("Refresh now", "立即刷新"))
                        .accessibility_label(locale.text("Refresh now", "立即刷新"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::RefreshStatusMonitor, window, cx);
                        })),
                )
                .child(
                    Button::new("status-monitor-close")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .tooltip(locale.text("Close", "关闭"))
                        .accessibility_label(locale.text("Close", "关闭"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::CloseStatusMonitor, window, cx);
                        })),
                ),
        );

    let dialog = div()
        .id("status-monitor-dialog")
        .key_context("MeerkatStatusMonitor")
        .track_focus(&view.monitor_focus)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .w(px(620.))
        .max_w_full()
        .max_h(px(620.))
        .flex()
        .flex_col()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .text_color(cx.theme().popover_foreground)
        .shadow_lg()
        .child(header)
        .child(
            div()
                .id("status-monitor-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .p_4()
                .flex()
                .flex_col()
                .gap_4()
                .child(desktop_card)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_medium()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text("Hosts", "主机")),
                        )
                        .child(host_cards),
                ),
        );

    div()
        .id("status-monitor-backdrop")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .bg(cx.theme().background.opacity(0.55))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, _, window, cx| {
                view.dispatch(DesktopAction::CloseStatusMonitor, window, cx);
            }),
        )
        .child(dialog)
}

/// Compact resource usage section embedded in Settings → Host → Overview.
pub(super) fn host_overview_card(
    view: &Conversation,
    cx: &mut Context<Conversation>,
) -> Option<Div> {
    if !view.state.settings_online() {
        return None;
    }
    let slot = view.state.settings_slot()?;
    let locale = view.state.locale();
    let title = locale.text("Resource usage", "资源使用");

    if !slot.client.welcome.capabilities.host_metrics {
        return Some(section(
            title,
            vec![
                row().child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale.text(
                            "This Host version does not support resource metrics.",
                            "当前 Host 版本不支持资源监控。",
                        )),
                ),
            ],
            cx,
        ));
    }

    let mut rows = Vec::new();
    if let Some(metrics) = slot.host_metrics.latest {
        let proc_summary = format!(
            "CPU {} · {} · {}",
            format_cpu_percent(metrics.process.cpu_percent_x10),
            format_bytes(metrics.process.memory_bytes),
            format_uptime(metrics.process.uptime_secs),
        );
        rows.push(
            row()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child(locale.text("Host process", "Host 进程")),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(monospace_font())
                        .text_color(cx.theme().foreground)
                        .child(proc_summary),
                ),
        );

        let machine_cpu_pct = metrics
            .machine
            .cpu_percent_x10
            .map(|x10| (f32::from(x10 as u16) / 10.0).clamp(0.0, 100.0));
        let cpu_label = if metrics.machine.cpu_cores > 0 {
            format!(
                "{} ({} {})",
                format_cpu_percent(metrics.machine.cpu_percent_x10),
                metrics.machine.cpu_cores,
                locale.text("cores", "核"),
            )
        } else {
            format_cpu_percent(metrics.machine.cpu_percent_x10)
        };
        rows.push(row().child(usage_bar_row(
            locale.text("Machine CPU", "整机 CPU"),
            cpu_label,
            machine_cpu_pct,
            cx,
        )));

        let mem_pct = memory_percent(
            metrics.machine.memory_used_bytes,
            metrics.machine.memory_total_bytes,
        );
        let mem_label = format!(
            "{} / {}",
            format_bytes(metrics.machine.memory_used_bytes),
            format_bytes(metrics.machine.memory_total_bytes),
        );
        rows.push(row().child(usage_bar_row(
            locale.text("Machine memory", "整机内存"),
            mem_label,
            mem_pct,
            cx,
        )));
    } else if let Some(error) = &slot.host_metrics.error {
        rows.push(
            row().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(error.clone()),
            ),
        );
    } else {
        rows.push(
            row().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text("Sampling…", "正在采样…")),
            ),
        );
    }

    Some(section(title, rows, cx))
}

fn host_metrics_body(metrics: HostMetricsView, locale: Locale, cx: &App) -> Div {
    let machine_cpu_pct = metrics
        .machine
        .cpu_percent_x10
        .map(|x10| (x10 as f32 / 10.0).clamp(0.0, 100.0));
    let cpu_label = if metrics.machine.cpu_cores > 0 {
        format!(
            "{} · {} {}",
            format_cpu_percent(metrics.machine.cpu_percent_x10),
            metrics.machine.cpu_cores,
            locale.text("cores", "核"),
        )
    } else {
        format_cpu_percent(metrics.machine.cpu_percent_x10)
    };
    let mem_pct = memory_percent(
        metrics.machine.memory_used_bytes,
        metrics.machine.memory_total_bytes,
    );
    let mem_label = format!(
        "{} / {}",
        format_bytes(metrics.machine.memory_used_bytes),
        format_bytes(metrics.machine.memory_total_bytes),
    );

    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(metric_stat(
                    locale.text("Host CPU", "Host CPU"),
                    format_cpu_percent(metrics.process.cpu_percent_x10),
                    cx,
                ))
                .child(metric_stat(
                    locale.text("Host Memory", "Host 内存"),
                    format_bytes(metrics.process.memory_bytes),
                    cx,
                ))
                .child(metric_stat(
                    locale.text("Uptime", "运行时长"),
                    format_uptime(metrics.process.uptime_secs),
                    cx,
                ))
                .child(metric_stat("PID", metrics.process.pid.to_string(), cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_3()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.6))
                .child(usage_bar_row(
                    locale.text("Machine CPU", "整机 CPU"),
                    cpu_label,
                    machine_cpu_pct,
                    cx,
                ))
                .child(usage_bar_row(
                    locale.text("Machine Memory", "整机内存"),
                    mem_label,
                    mem_pct,
                    cx,
                )),
        )
}

fn surface_card(id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap_3()
        .px_4()
        .py_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

fn pill(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded_sm()
        .bg(cx.theme().secondary)
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn metric_stat(label: &'static str, value: String, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .text_sm()
                .font_family(monospace_font())
                .text_color(cx.theme().foreground)
                .child(value),
        )
}

fn usage_bar_row(label: &'static str, value: String, percent: Option<f32>, cx: &App) -> Div {
    let pct = percent.unwrap_or(0.0).clamp(0.0, 100.0);
    let fill_color = if pct >= 90.0 {
        cx.theme().danger
    } else if pct >= 75.0 {
        cx.theme().warning
    } else {
        cx.theme().primary
    };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(monospace_font())
                        .text_color(cx.theme().foreground)
                        .child(value),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .bg(cx.theme().secondary)
                .overflow_hidden()
                .when(percent.is_some(), |track| {
                    track.child(
                        div()
                            .h_full()
                            .w(relative(pct / 100.0))
                            .rounded_full()
                            .bg(fill_color),
                    )
                }),
        )
}

fn memory_percent(used: u64, total: u64) -> Option<f32> {
    if total == 0 {
        return None;
    }
    Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
}
