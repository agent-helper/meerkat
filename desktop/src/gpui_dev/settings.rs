use super::{Conversation, DesktopAction};
use crate::gpui_dev::monospace_font;
use crate::state::{HostKey, HostTab, SettingsPage};
use gpui_kit::component::ThemeMode;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    assets::IconName,
    base::{Selectable, StyledExt},
    component::{
        ActiveTheme, Disableable, Icon, IndexPath, Sizable,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
        select::{Select, SelectEvent, SelectItem, SelectState},
        switch::Switch,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat::config::{Appearance, DesktopAnimation, FontSizes, InputStyle, SessionFoldStrategy};
use meerkat_presentation::language::{Language, Locale};
use meerkat_presentation::paths::display_path;
use meerkat_protocol::view::Provider;

pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> impl IntoElement {
    let locale = view.state.locale();
    if view.state.configuration_recovery_pending {
        return div()
            .flex_1()
            .p_6()
            .text_sm()
            .child(locale.text("Recovering configuration", "正在恢复配置"))
            .into_any_element();
    }
    let page = view.state.settings_page();
    let heading = |label| {
        div()
            .px_2()
            .pt_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(label)
    };
    let palette = super::palette(cx);
    let nav_row = |id: SharedString, label: SharedString, target: SettingsPage| {
        let icon = match &target {
            SettingsPage::Interface => IconName::Sun,
            SettingsPage::General => IconName::SlidersHorizontal,
            SettingsPage::Notifications => IconName::Bell,
            SettingsPage::Pet => IconName::PawPrint,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            SettingsPage::Buddy => IconName::Radio,
            SettingsPage::Shortcuts => IconName::Keyboard,
            SettingsPage::Account => IconName::User,
            SettingsPage::Workspaces | SettingsPage::Workspace(_) => IconName::Folder,
            SettingsPage::Host(HostKey::Local) => IconName::Laptop,
            SettingsPage::Host(HostKey::Remote(_)) => IconName::Server,
            SettingsPage::About => IconName::Info,
        };
        Button::new(id)
            .ghost()
            .w_full()
            .h(px(30.))
            .justify_start()
            .selected(
                page == target
                    || matches!(page, SettingsPage::Workspace(_))
                        && target == SettingsPage::Workspaces,
            )
            .accessibility_label(label.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .child(
                        if target == SettingsPage::Workspaces {
                            super::history::workspace_icon()
                        } else {
                            Icon::new(icon)
                        }
                        .size(px(15.))
                        .text_color(super::color(palette.muted)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(label)),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                view.dispatch(DesktopAction::OpenSettingsPage(target.clone()), window, cx);
            }))
    };
    let app_pages = [
        (
            "general",
            locale.text("General", "通用"),
            SettingsPage::General,
        ),
        (
            "interface",
            locale.text("Interface", "界面"),
            SettingsPage::Interface,
        ),
        (
            "notifications",
            locale.text("Notifications", "通知"),
            SettingsPage::Notifications,
        ),
        (
            "workspaces",
            locale.text("Workspaces", "工作区"),
            SettingsPage::Workspaces,
        ),
        (
            "pet",
            locale.text("Desktop pet", "桌面宠物"),
            SettingsPage::Pet,
        ),
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        ("buddy", "Hey Buddy", SettingsPage::Buddy),
        (
            "shortcuts",
            locale.text("Shortcuts", "快捷键"),
            SettingsPage::Shortcuts,
        ),
    ];
    let account_entry = crate::cloud_account::configured_origin().map(|_| {
        let account = view.cloud_account.read(cx);
        let signed_in = account.is_signed_in();
        let (title, subtitle) = account.sidebar_summary(locale);
        let (avatar_bg, avatar_fg) = if signed_in {
            (cx.theme().success.opacity(0.14), cx.theme().success)
        } else {
            (cx.theme().secondary, cx.theme().muted_foreground)
        };
        div()
            .pb_2()
            .mb_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("account")
                    .ghost()
                    .w_full()
                    .h(px(52.))
                    .px_2()
                    .justify_start()
                    .selected(page == SettingsPage::Account)
                    .accessibility_label(title.clone())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .w_full()
                            .min_w_0()
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(avatar_bg)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::User)
                                            .size(px(15.))
                                            .text_color(avatar_fg),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().truncate().text_sm().font_medium().child(title))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.dispatch(
                            DesktopAction::OpenSettingsPage(SettingsPage::Account),
                            window,
                            cx,
                        );
                    })),
            )
    });
    let mut nav = div()
        .id("settings-navigation")
        .w(px(super::history::SIDEBAR_WIDTH))
        .flex_none()
        .min_h_0()
        .overflow_y_scrollbar()
        .px_3()
        .pt_2()
        .pb_3()
        .flex()
        .flex_col()
        .gap(px(2.))
        .bg(super::sidebar_fill(cx))
        .border_r_1()
        .border_color(cx.theme().border)
        .when_some(account_entry, |nav, entry| nav.child(entry))
        .child(heading(locale.text("App", "应用")))
        .children(
            app_pages
                .iter()
                .cloned()
                .map(|(id, label, page)| nav_row(id.into(), label.into(), page)),
        )
        .child(heading(locale.text("Host", "主机")));
    let mut remote_heading = false;
    for host in crate::host_settings_model::hosts(&view.state) {
        use crate::operation_text::LinkTone;
        let key = host.key;
        let (id, icon) = match &key {
            HostKey::Local => ("local-host".to_owned(), IconName::Laptop),
            HostKey::Remote(id) => {
                if !remote_heading {
                    nav = nav.child(heading(locale.text("Remote Hosts", "远程主机")));
                    remote_heading = true;
                }
                (format!("host/{}", id.as_str()), IconName::Server)
            }
        };
        let expanded = view.state.expanded_settings_host.as_ref() == Some(&key);
        let selected = page == SettingsPage::Host(key.clone());
        let (status, tint) = match host.tone {
            LinkTone::Connected => (locale.text("Connected", "已连接"), cx.theme().success),
            LinkTone::Pending => (locale.text("Connecting", "连接中"), cx.theme().warning),
            LinkTone::Failed => (locale.text("Unavailable", "不可用"), cx.theme().danger),
            LinkTone::Off => (
                locale.text("Not connected", "未连接"),
                cx.theme().muted_foreground,
            ),
        };
        let toggle_key = key.clone();
        nav = nav.child(
            Button::new(SharedString::from(id.clone()))
                .ghost()
                .w_full()
                .h(px(30.))
                .justify_start()
                .selected(selected && !expanded)
                .accessibility_label(format!("{} · {}", host.name, status))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(px(12.)),
                        )
                        .child(Icon::new(icon).size(px(15.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .child(host.name),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(tint)
                                .child(div().size_1p5().rounded_full().bg(tint))
                                .child(status),
                        ),
                )
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.dispatch(
                        DesktopAction::ToggleSettingsHost(toggle_key.clone()),
                        window,
                        cx,
                    );
                })),
        );
        if expanded {
            for (tab, label) in [
                (HostTab::Overview, locale.text("Overview", "概览")),
                (HostTab::Remote, locale.text("Remote control", "远程控制")),
                (
                    HostTab::Agents,
                    locale.text("Agent runtimes", "Agent 运行环境"),
                ),
                (HostTab::Usage, locale.text("Usage", "用量")),
                (HostTab::Github, "GitHub"),
                (HostTab::Worktrees, locale.text("Worktrees", "Worktree")),
            ] {
                let key = key.clone();
                nav = nav.child(
                    Button::new(SharedString::from(format!("{id}/{tab:?}")))
                        .ghost()
                        .w_full()
                        .h(px(30.))
                        .pl(px(34.))
                        .selected(selected && view.state.host_tab() == tab)
                        .accessibility_label(label)
                        .child(div().w_full().min_w_0().truncate().text_xs().child(label))
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.dispatch(
                                DesktopAction::OpenHostSection(key.clone(), tab),
                                window,
                                cx,
                            );
                        })),
                );
            }
        }
    }
    nav = nav
        .child(
            Button::new("add-host")
                .ghost()
                .w_full()
                .justify_start()
                .accessibility_label(locale.text("Add Host", "新增主机"))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .text_color(super::color(palette.muted))
                        .child(Icon::new(IconName::Plus).size(px(15.)))
                        .child(locale.text("Add Host", "新增主机")),
                )
                .on_click(cx.listener(move |_, _, window, cx| {
                    super::host_settings::add_host_dialog(locale, window, cx)
                })),
        )
        .child(div().mx_2().my_2().h(px(1.)).bg(cx.theme().border))
        .child(nav_row(
            "about".into(),
            locale.text("About", "关于").into(),
            SettingsPage::About,
        ));

    if let SettingsPage::Workspace(id) = &page
        && let Some(browser) = &view.state.workspace_git.browser
        && browser.workspace == *id
    {
        return div()
            .id("settings-root")
            .flex_1()
            .min_h_0()
            .flex()
            .child(nav)
            .child(super::project_workspaces::browser::render(
                view, browser, cx,
            ))
            .into_any_element();
    }
    let title = match &page {
        SettingsPage::Interface => locale.text("Interface", "界面").into(),
        SettingsPage::General => locale.text("General", "通用").into(),
        SettingsPage::Notifications => locale.text("Notifications", "通知").into(),
        SettingsPage::Pet => locale.text("Desktop pet", "桌面宠物").into(),
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        SettingsPage::Buddy => "Hey Buddy".into(),
        SettingsPage::Shortcuts => locale.text("Shortcuts", "快捷键").into(),
        SettingsPage::Account => locale.text("Account", "账号").into(),
        SettingsPage::Workspaces => locale.text("Workspaces", "工作区").into(),
        SettingsPage::Workspace(id) => view
            .state
            .config
            .project_workspaces
            .get(*id)
            .expect("resolved workspace page")
            .name()
            .to_owned(),
        SettingsPage::About => locale.text("About", "关于").into(),
        SettingsPage::Host(HostKey::Local) => locale.text("This computer", "本机").into(),
        SettingsPage::Host(HostKey::Remote(id)) => view
            .state
            .hosts
            .remotes()
            .iter()
            .find(|remote| remote.host_id == id.as_str())
            .map(|remote| remote.alias.as_ref().unwrap_or(&remote.name).clone())
            .unwrap_or_else(|| id.as_str().to_owned()),
    };
    let scroll_id = match &page {
        SettingsPage::Host(key) => format!("settings/host/{key:?}/{:?}", view.state.host_tab()),
        _ => format!("settings/{page:?}"),
    };
    let panel = div().w_full().max_w(px(600.)).flex().flex_col().gap_6();
    let panel = panel.when(matches!(page, SettingsPage::Host(_)), |panel| {
        panel.child(super::host_settings::header(view, cx))
    });
    let panel = match page {
        SettingsPage::Interface => interface(panel, view, cx),
        SettingsPage::General => general(panel, view, cx),
        SettingsPage::Notifications => notifications(panel, view, cx),
        SettingsPage::Pet => pet(panel, view, cx),
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        SettingsPage::Buddy => panel.child(buddy_settings(view, cx)),
        SettingsPage::Shortcuts => super::settings_shortcuts::render(panel, locale, cx),
        SettingsPage::Account => panel.child(super::cloud_account::render_content(
            &view.cloud_account,
            locale,
            cx,
        )),
        SettingsPage::Workspaces => panel.child(super::project_workspaces::render_list(view, cx)),
        SettingsPage::Workspace(id) => {
            panel.child(super::project_workspaces::render_settings(view, id, cx))
        }
        SettingsPage::About => about(panel, view, cx),
        SettingsPage::Host(_) => panel.child(super::host_settings::render(view, cx)),
    };
    let fixed_title = !matches!(
        view.state.settings_page(),
        SettingsPage::About | SettingsPage::Host(_)
    );
    div()
        .id("settings-root")
        .on_drop(cx.listener(|view, paths: &ExternalPaths, window, cx| {
            if view.state.settings_page() == SettingsPage::Pet {
                view.import_sprite_files(paths.paths().to_vec(), window, cx);
            }
        }))
        .flex_1()
        .min_h_0()
        .flex()
        .child(nav)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .bg(cx.theme().background)
                .when(fixed_title, |body| {
                    body.child(
                        div()
                            .flex_none()
                            .w_full()
                            .px_6()
                            .pt_6()
                            .pb_5()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .w_full()
                                    .max_w(rems(37.5))
                                    .text_size(rems(22. / 16.))
                                    .font_semibold()
                                    .child(title),
                            ),
                    )
                })
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "{scroll_id}/{:?}",
                            view.state.host_tab()
                        )))
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scrollbar()
                        .flex()
                        .flex_col()
                        .items_center()
                        .px_6()
                        .pb_12()
                        .when(!fixed_title, |body| body.pt_6())
                        .child(panel),
                ),
        )
        .into_any_element()
}

pub(super) fn card(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .rounded(px(10.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(super::color(super::palette(cx).group))
}

pub(super) fn section(title: impl Into<SharedString>, rows: Vec<Div>, cx: &App) -> Div {
    section_with_heading(
        div().px_1().text_sm().font_semibold().child(title.into()),
        rows,
        cx,
    )
}

pub(super) fn section_with_heading(heading: impl IntoElement, rows: Vec<Div>, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(heading)
        .child(grouped_rows(rows, cx))
}

fn grouped_rows(rows: Vec<Div>, cx: &App) -> Div {
    card(cx).children(rows.into_iter().enumerate().map(|(index, row)| {
        row.when(index > 0, |row| {
            row.border_t_1().border_color(cx.theme().border)
        })
    }))
}

pub(super) fn row() -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .min_h(px(48.))
        .px_4()
        .py_3()
}

fn about_header(locale: Locale, muted: Hsla, badge_fill: Hsla) -> Div {
    static ICON: std::sync::OnceLock<std::sync::Arc<gpui_kit::Image>> = std::sync::OnceLock::new();
    let icon = ICON.get_or_init(|| {
        std::sync::Arc::new(gpui_kit::Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../assets/meerkat-icon-sentry-transparent.png").to_vec(),
        ))
    });
    let version = format!(
        "{} {}",
        locale.text("Version", "版本"),
        env!("CARGO_PKG_VERSION")
    );
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(
            img(icon.clone())
                .size(px(72.))
                .flex_none()
                .object_fit(ObjectFit::Contain),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(rems(22. / 16.))
                        .font_semibold()
                        .child("Meerkat"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .child(
                            div()
                                .debug_selector(|| "about-version".into())
                                .child(version),
                        )
                        .when(cfg!(debug_assertions), |row| {
                            row.child(
                                div()
                                    .debug_selector(|| "about-build".into())
                                    .flex_none()
                                    .rounded_md()
                                    .bg(badge_fill)
                                    .px_2()
                                    .text_xs()
                                    .child(locale.text("Development build", "开发构建")),
                            )
                        }),
                ),
        )
}

fn about(panel: Div, view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let panel = panel.child(about_header(
        locale,
        cx.theme().muted_foreground,
        cx.theme().sidebar,
    ));
    let Some(path) = view.state.config_path.parent() else {
        return panel;
    };
    let folder = |id, label, path: std::path::PathBuf| {
        row()
            .child(
                div().flex_1().min_w_0().text_sm().child(label).child(
                    div()
                        .truncate()
                        .text_xs()
                        .font_family(monospace_font())
                        .text_color(cx.theme().muted_foreground)
                        .child(display_path(&path)),
                ),
            )
            .child(
                Button::new(id)
                    .small()
                    .outline()
                    .icon(IconName::FolderOpen)
                    .label(locale.text("Open", "打开"))
                    .accessibility_label(format!("{} {label}", locale.text("Open", "打开")))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.state.system_error = crate::system::open_folder(&path).err();
                        cx.notify();
                    })),
            )
    };
    let config = folder(
        "open-config-directory",
        locale.text("Configuration directory", "配置目录"),
        path.to_path_buf(),
    );
    let logs = match meerkat::logging::directory(path) {
        Some(logs) => folder(
            "open-log-directory",
            locale.text("Log directory", "日志目录"),
            logs,
        ),
        None => row().child(
            div()
                .text_sm()
                .child(locale.text("Log output", "日志输出"))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale.text(
                            "Development logs are written to the terminal.",
                            "开发构建的日志输出到终端。",
                        )),
                ),
        ),
    };
    panel.child(section(
        locale.text("Folders", "文件夹"),
        vec![config, logs],
        cx,
    ))
}

const APPEARANCE_PREVIEW_WIDTH: f32 = 96.;
const APPEARANCE_PREVIEW_RADIUS: f32 = 8.;
const APPEARANCE_PREVIEW_BORDER: f32 = 1.;

fn appearance_preview(
    prefs: &meerkat::config::ThemePreferences,
    mode: ThemeMode,
    split: bool,
) -> Div {
    let dark = mode.is_dark();
    let palette = &crate::theme::for_mode(prefs, mode).palette;
    let ink = super::color(palette.border);
    let rule = |width| div().w(px(width)).h(px(3.)).rounded_full().bg(ink);
    let inner_radius = px(APPEARANCE_PREVIEW_RADIUS - APPEARANCE_PREVIEW_BORDER);
    let half_width = APPEARANCE_PREVIEW_WIDTH / 2. - APPEARANCE_PREVIEW_BORDER;
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .relative()
        .overflow_hidden()
        .bg(super::color(palette.bg))
        // Paint the fill with its own outer corners so it meets the border even
        // when descendant clipping is rectangular.
        .when(!split || !dark, |preview| {
            preview.rounded_tl(inner_radius).rounded_bl(inner_radius)
        })
        .when(!split || dark, |preview| {
            preview.rounded_tr(inner_radius).rounded_br(inner_radius)
        })
        .child(
            div()
                .absolute()
                .top(px(9.))
                .left(px(if dark && split { 8. - half_width } else { 8. }))
                .w(px(80.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .size(px(7.))
                        .rounded_full()
                        .bg(super::color(palette.faint)),
                )
                .child(rule(38.))
                .child(rule(26.))
                .child(
                    div()
                        .self_end()
                        .w(px(29.))
                        .h(px(9.))
                        .rounded_md()
                        .bg(super::color(palette.accent)),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(10.))
                        .rounded_md()
                        .border_1()
                        .border_color(ink),
                ),
        )
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn buddy_hint_row(hint: &'static str) -> Div {
    row().child(div().w_full().min_w_0().text_sm().child(hint))
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn buddy_pairing(
    devices: &crate::buddy::Devices,
    adding: &crate::buddy::Bridge,
    writable: bool,
    locale: meerkat_presentation::language::Locale,
    cx: &Context<Conversation>,
) -> Div {
    use crate::buddy::ConnectionStatus;

    let status = adding.status();
    let searching = status == ConnectionStatus::Searching;
    let nearby: Vec<_> = adding
        .devices()
        .iter()
        .filter(|(id, _)| !devices.devices().contains_key(*id))
        .collect();
    let (title, detail, retry) = match status {
        ConnectionStatus::Searching if !nearby.is_empty() => (
            locale.text("Nearby devices", "附近设备"),
            locale.text("Choose the Buddy you want to pair.", "选择要配对的 Buddy。"),
            false,
        ),
        ConnectionStatus::Searching => (
            locale.text("Searching for nearby devices", "正在搜索附近设备"),
            locale.text(
                "Turn on your Buddy and keep it near this computer.",
                "打开 Buddy 并把它放在这台电脑旁。",
            ),
            false,
        ),
        ConnectionStatus::WaitingForDevice | ConnectionStatus::Connecting => (
            locale.text("Connecting", "正在连接"),
            locale.text("Keep your Buddy nearby.", "请把 Buddy 放在电脑旁。"),
            false,
        ),
        ConnectionStatus::Verifying => (
            locale.text("Waiting for Bluetooth pairing", "正在等待蓝牙配对"),
            locale.text(
                "If the system asks for a code, enter the six digits shown on your Buddy.",
                "如果系统弹出配对窗口，请输入 Buddy 屏幕上的六位码。",
            ),
            false,
        ),
        ConnectionStatus::Finishing | ConnectionStatus::Connected => (
            locale.text("Finishing setup", "正在完成设置"),
            locale.text("Keep your Buddy nearby.", "请把 Buddy 放在电脑旁。"),
            false,
        ),
        ConnectionStatus::PoweredOff => (
            locale.text("Bluetooth is off", "蓝牙已关闭"),
            locale.text("Turn on Bluetooth in system settings.", "请在系统设置中开启蓝牙。"),
            true,
        ),
        ConnectionStatus::Unauthorized => (
            locale.text("Bluetooth permission required", "需要蓝牙权限"),
            locale.text(
                "Allow Meerkat to use Bluetooth in system privacy settings.",
                "请在系统隐私设置中允许 Meerkat 使用蓝牙。",
            ),
            true,
        ),
        ConnectionStatus::Unsupported => (
            locale.text("Bluetooth is unsupported", "这台电脑不支持蓝牙"),
            locale.text("Buddy requires Bluetooth to pair.", "配对 Buddy 需要蓝牙。"),
            false,
        ),
        ConnectionStatus::Unavailable => (
            locale.text("Bluetooth is unavailable", "蓝牙暂不可用"),
            locale.text(
                "Check your computer’s Bluetooth settings and try again.",
                "请检查系统蓝牙状态后重试。",
            ),
            true,
        ),
        ConnectionStatus::PairingLost => (
            locale.text("Bluetooth pairing expired", "蓝牙配对已失效"),
            locale.text(
                "Forget this Buddy in macOS Bluetooth settings and try again. If this is the same computer and Buddy shows a pairing countdown, press B once to exit it.",
                "先在 macOS 蓝牙设置中忽略这台 Buddy 并重试。如果仍用同一台电脑且 Buddy 正在配对倒计时，请短按 B（Passport 为 DOWN）退出倒计时。",
            ),
            true,
        ),
        ConnectionStatus::Idle
        | ConnectionStatus::Reconnecting
        | ConnectionStatus::Disconnected
        | ConnectionStatus::SetupFailed => (
            locale.text("Could not add Buddy", "未能添加 Buddy"),
            locale.text(
                "Keep Buddy nearby. If switching computers, make sure the pairing countdown is still running.",
                "请把 Buddy 放在电脑旁。如果正在换电脑，确认设备仍在配对倒计时。",
            ),
            true,
        ),
    };

    let summary = div()
        .flex()
        .items_start()
        .gap_3()
        .p_4()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size_9()
                .rounded_lg()
                .bg(cx.theme().muted)
                .child(
                    Icon::new(if searching {
                        IconName::Search
                    } else {
                        IconName::Radio
                    })
                    .size(px(18.))
                    .text_color(cx.theme().muted_foreground),
                ),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .gap_1()
                .child(div().text_sm().font_semibold().child(title))
                .when_some(adding.name(), |summary, name| {
                    summary.child(div().text_xs().truncate().child(name.to_owned()))
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                )
                .when(retry, |summary| {
                    summary.child(
                        div().pt_2().child(
                            Button::new("buddy-rescan")
                                .small()
                                .primary()
                                .label(locale.text("Scan again", "重新扫描"))
                                .disabled(!writable)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.dispatch(DesktopAction::ScanBuddy, window, cx);
                                })),
                        ),
                    )
                }),
        );

    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .px_1()
                .child(div().text_sm().font_semibold().child(locale.text("Add Buddy", "添加设备")))
                .child(
                    Button::new("buddy-cancel")
                        .small()
                        .outline()
                        .label(locale.text("Cancel", "取消"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::CancelBuddyPairing, window, cx);
                        })),
                ),
        )
        .child(card(cx).child(summary).when(searching, |list| {
            list.children(nearby.into_iter().map(|(id, name)| {
                let action = DesktopAction::PairBuddy(id.clone());
                row()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Icon::new(IconName::Radio)
                            .size(px(16.))
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name.clone()))
                    .child(
                        Button::new((ElementId::from("buddy-connect"), id.clone()))
                            .small()
                            .outline()
                            .label(locale.text("Connect", "连接"))
                            .accessibility_label(format!("{} {name}", locale.text("Connect to", "连接")))
                            .disabled(!writable)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.dispatch(action.clone(), window, cx);
                            })),
                    )
            }))
        }))
        .when(searching, |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_1()
                    .child(div().text_sm().font_semibold().child(locale.text(
                        "Switching computers?",
                        "要换一台电脑？",
                    )))
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                        locale.text(
                            "On Buddy, open Menu → Bluetooth → Pair new computer, then select it here before the countdown ends.",
                            "在 Buddy 上打开 Menu → Bluetooth → Pair new computer，再在倒计时结束前从这里选择设备。",
                        ),
                    )),
            )
        })
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn buddy_settings(view: &Conversation, cx: &Context<Conversation>) -> Div {
    let locale = view.state.locale();
    use crate::buddy::ConnectionStatus;
    use gpui_kit::component::tab::{Tab, TabBar};

    let Some(devices) = &view.state.buddy else {
        return div();
    };
    let writable =
        !view.state.configuration_load_failed && !view.state.configuration_recovery_pending;
    if let Some(adding) = devices.adding() {
        return buddy_pairing(devices, adding, writable, locale, cx);
    }
    let selected = devices.selected();
    let button = |id, label, action: DesktopAction, disabled| {
        Button::new(id)
            .small()
            .outline()
            .label(label)
            .disabled(disabled)
            .on_click(cx.listener(move |view, _, window, cx| {
                view.dispatch(action.clone(), window, cx);
            }))
    };
    let add_device = || {
        button(
            "buddy-add",
            locale.text("Add Buddy", "添加设备"),
            DesktopAction::ScanBuddy,
            !writable,
        )
    };
    let Some((id, buddy)) = selected else {
        return card(cx).child(
            row()
                .child(
                    Icon::new(IconName::Radio)
                        .size(px(18.))
                        .text_color(cx.theme().muted_foreground),
                )
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .child(locale.text("Connect your Buddy", "连接你的 Buddy")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text(
                                    "Turn on your Buddy and keep it nearby.",
                                    "打开 Buddy 并把它放在电脑旁。",
                                )),
                        ),
                )
                .child(add_device().primary().icon(IconName::Plus)),
        );
    };
    let connected = buddy.is_connected();
    let forgetting = buddy.forgetting();
    let not_connected = locale.text("Not connected", "未连接");
    let pairing_again = buddy.repairing_saved_device();
    let connection = buddy.status();
    let (status, hint) = match connection {
        ConnectionStatus::Connected => (locale.text("Buddy connected", "Buddy 已连接"), None),
        ConnectionStatus::PairingLost => (
            locale.text("Bluetooth pairing expired", "蓝牙配对已失效"),
            Some(locale.text(
                "If this Buddy is still paired in your system Bluetooth settings, remove it there. Exit any pairing countdown with a short press of B (DOWN on Passport), then pair again here.",
                "若系统蓝牙设置中仍有这台 Buddy 的配对记录，请先移除。若设备正在配对倒计时，请短按 B（Passport 为 DOWN）退出，再在这里重新配对。",
            )),
        ),
        ConnectionStatus::Connecting | ConnectionStatus::Verifying | ConnectionStatus::Finishing
            if pairing_again => (
            locale.text("Pairing again", "正在重新配对"),
            Some(locale.text(
                "If the system asks for a code, enter the six digits shown on your Buddy.",
                "如果系统弹出配对框，请输入 Buddy 屏幕上的六位码。",
            )),
        ),
        ConnectionStatus::WaitingForDevice => (
            locale.text("Waiting for Buddy", "正在等待 Buddy 上线"),
            Some(locale.text(
                "Turn on this Buddy and bring it nearby.",
                "请打开 Buddy 并放在电脑旁。",
            )),
        ),
        ConnectionStatus::Connecting | ConnectionStatus::Reconnecting => (
            if connection == ConnectionStatus::Reconnecting {
                locale.text("Retrying connection", "正在重试连接")
            } else {
                locale.text("Connecting", "正在连接")
            },
            Some(locale.text(
                "Keep this Buddy powered on and nearby. If it shows a pairing countdown and you’re using the same computer, press B (DOWN on Passport) once to exit it.",
                "请保持 Buddy 开机并靠近电脑。如果用的是同一台电脑且设备正在配对倒计时，请短按 B（Passport 为 DOWN）退出。",
            )),
        ),
        ConnectionStatus::Verifying => (
            locale.text("Waiting for Bluetooth pairing", "正在等待蓝牙配对"),
            Some(locale.text(
                "If the system asks for a code, enter the six digits shown on your Buddy.",
                "如果系统弹出配对框，请输入 Buddy 屏幕上的六位码。",
            )),
        ),
        ConnectionStatus::Finishing => (
            locale.text("Finishing setup", "正在完成连接"),
            None,
        ),
        ConnectionStatus::PoweredOff => (
            locale.text("Bluetooth is off", "蓝牙已关闭"),
            Some(locale.text("Turn on Bluetooth in system settings.", "请在系统设置中开启蓝牙。")),
        ),
        ConnectionStatus::Unauthorized => (
            locale.text("Meerkat needs Bluetooth access", "Meerkat 需要蓝牙权限"),
            Some(locale.text("Allow Meerkat to use Bluetooth in system privacy settings.", "请在系统隐私设置中允许 Meerkat 使用蓝牙。")),
        ),
        ConnectionStatus::Unsupported => (
            locale.text("Bluetooth is unsupported", "这台电脑不支持蓝牙"),
            None,
        ),
        ConnectionStatus::Unavailable => (
            locale.text("Bluetooth is unavailable", "蓝牙暂不可用"),
            Some(locale.text("Check your computer’s Bluetooth settings and try again.", "请检查系统蓝牙状态后重试。")),
        ),
        ConnectionStatus::Disconnected | ConnectionStatus::SetupFailed if buddy.can_retry() => (
            locale.text("Automatic retries exhausted", "自动重试已用完"),
            Some(locale.text(
                "Keep Buddy powered on and nearby, then try again.",
                "请保持 Buddy 开机并靠近电脑，再试一次。",
            )),
        ),
        _ => (not_connected, None),
    };
    let header = row()
        .child(div().flex_1().text_sm().child(status))
        .when(
            connection == ConnectionStatus::PairingLost || buddy.can_retry(),
            |header| {
                header.child(button(
                    "buddy-reconnect",
                    if connection == ConnectionStatus::PairingLost {
                        locale.text("Pair again", "重新配对")
                    } else {
                        locale.text("Retry now", "立即重试")
                    },
                    DesktopAction::ReconnectBuddy(id.to_owned()),
                    false,
                ))
            },
        )
        .child(
            button(
                "buddy-forget",
                if forgetting {
                    locale.text("Forgetting", "正在忘记")
                } else if connected {
                    locale.text("Forget device", "忘记设备")
                } else {
                    locale.text("Remove pairing", "移除匹配")
                },
                if connected {
                    DesktopAction::ForgetBuddy(id.to_owned())
                } else {
                    DesktopAction::RemoveBuddyPairing(id.to_owned())
                },
                !writable || forgetting,
            )
            .danger(),
        );
    let mut rows = vec![header];
    if let Some(hint) = hint {
        rows.push(buddy_hint_row(hint));
    }
    if !connected && !forgetting {
        rows.push(buddy_hint_row(locale.text(
            "Remove pairing deletes the saved record in Meerkat only.",
            "移除匹配只删除 Meerkat 中的配对记录。",
        )));
    }
    if connected && buddy.volume().is_some() {
        let controls = &view.settings_controls.buddy_volume;
        let label = locale.text("Volume", "音量");
        rows.push(
            row()
                .child(div().flex_1().text_sm().child(label))
                .child(
                    div().w(px(144.)).child(
                        gpui_kit::component::slider::Slider::new(&controls.slider)
                            .accessibility_label(label),
                    ),
                )
                .child(
                    div().w_24().child(
                        gpui_kit::component::input::NumberInput::new(&controls.input)
                            .small()
                            .accessibility_label(label)
                            .suffix(div().child("%")),
                    ),
                ),
        );
    }
    if connected
        && let Some(device) = view
            .state
            .config
            .buddy_devices
            .iter()
            .find(|device| device.id == id)
    {
        for (switch, label, checked, action) in [
            (
                "buddy-approval-sound",
                locale.text("Approval sound", "审批提示音"),
                device.approval_sound,
                DesktopAction::SetBuddyApprovalSound as fn(String, bool) -> DesktopAction,
            ),
            (
                "buddy-completion-sound",
                locale.text("Completion sound", "完成提示音"),
                device.completion_sound,
                DesktopAction::SetBuddyCompletionSound as fn(String, bool) -> DesktopAction,
            ),
        ] {
            let id = id.to_owned();
            rows.push(
                row().child(div().flex_1().text_sm().child(label)).child(
                    Switch::new(switch)
                        .small()
                        .checked(checked)
                        .disabled(!writable || forgetting)
                        .on_change(cx.listener(move |view, enabled: &bool, window, cx| {
                            view.dispatch(action(id.clone(), *enabled), window, cx);
                        })),
                ),
            );
        }
        if buddy.volume_error() {
            rows.push(row().child(locale.text("Could not save volume", "无法保存音量")));
        }
    }
    let mut panel = div().flex().flex_col().gap_6();
    let mut details_title: SharedString = locale.text("Settings", "设置").into();
    let navigation = div().flex().min_w_0().items_center().gap_3();
    let visible_devices: Vec<_> = devices
        .devices()
        .iter()
        .filter(|(_, bridge)| !bridge.device_reset_pending())
        .collect();
    if visible_devices.len() > 1 {
        let current = id;
        let mut ids = Vec::with_capacity(visible_devices.len());
        let mut tabs = Vec::with_capacity(visible_devices.len());
        let mut selected_index = 0;
        for (id, bridge) in visible_devices {
            let name = bridge.name().unwrap_or("Hey Buddy");
            if current == id {
                selected_index = ids.len();
                details_title = format!("{name} · {}", locale.text("Settings", "设置")).into();
            }
            let status = if bridge.is_connected() {
                locale.text("Connected", "已连接")
            } else {
                not_connected
            };
            ids.push(id.clone());
            tabs.push(
                Tab::new()
                    .label(name.to_owned())
                    .aria_label(format!("{name} · {status}"))
                    .suffix(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    ),
            );
        }
        let tab_bar = TabBar::new("buddy-device-tabs")
            .underline()
            .selected_index(selected_index)
            .children(tabs)
            .on_click(cx.listener(move |view, index: &usize, window, cx| {
                if let Some(id) = ids.get(*index) {
                    view.dispatch(DesktopAction::SelectBuddy(id.clone()), window, cx);
                }
            }));
        panel = panel.child(
            navigation
                .child(div().flex_1().min_w_0().child(tab_bar))
                .child(div().flex_shrink_0().child(add_device())),
        );
    } else {
        panel = panel.child(
            navigation
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .font_semibold()
                        .child(buddy.name().unwrap_or("Hey Buddy").to_owned()),
                )
                .child(div().flex_shrink_0().child(add_device())),
        );
    }
    use crate::buddy::hardware::{ControlLayout, DeviceProfile};

    let profile = DeviceProfile::for_model(buddy.model());
    if let Some(model) = buddy.model() {
        panel = panel.child(
            card(cx).child(
                row()
                    .child(
                        img(profile.diagram)
                            .w(px(192.))
                            .h(px(115.2))
                            .object_fit(ObjectFit::Contain)
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_semibold()
                            .child(model.to_owned())
                            .when(profile.controls == ControlLayout::Unknown, |label| {
                                label.child(
                                    div()
                                        .text_xs()
                                        .font_normal()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(locale.text("Unknown device", "未知设备")),
                                )
                            }),
                    ),
            ),
        );
    }
    let panel = panel.child(section(details_title, rows, cx));
    let (menu, power_off, screen_toggle) = match profile.controls {
        ControlLayout::StickS3 => (
            locale.text("Hold A (Menu)", "长按 A（Menu）"),
            locale.text("Double-click PWR", "双击 PWR"),
            true,
        ),
        ControlLayout::Waveshare => (
            locale.text("Menu / hold A", "Menu / 长按 A"),
            locale.text("Hold PWR for about 6 seconds", "长按 PWR 约 6 秒"),
            true,
        ),
        ControlLayout::Passport => (
            "Menu",
            locale.text("Hold PWR for about 2 seconds", "长按 PWR 约 2 秒"),
            false,
        ),
        ControlLayout::Unknown => return panel,
    };
    let mut controls = vec![
        (
            locale.text("Next screen / approve", "切换画面 / 批准审批"),
            "A",
        ),
        (
            locale.text("Scroll, next page / deny", "滚动、翻页 / 拒绝审批"),
            "B",
        ),
        (locale.text("Open device menu", "打开设备菜单"), menu),
        (
            locale.text("Exit to home", "退出到主页"),
            if profile.controls == ControlLayout::Passport {
                locale.text("Press Menu in Settings", "在设置中按 Menu")
            } else {
                locale.text("Select Back in Menu", "在菜单中选择 Back")
            },
        ),
        (
            locale.text("Move in menu / select", "菜单下移 / 确认"),
            "A / B",
        ),
        (
            locale.text("Switch Agent on usage screen", "用量页切换 Agent"),
            "B",
        ),
    ];
    if screen_toggle {
        controls.push((
            locale.text("Toggle screen", "关闭或唤醒屏幕"),
            locale.text("Press PWR", "短按 PWR"),
        ));
        controls.push((
            locale.text("Dizzy animation", "眩晕动画"),
            locale.text("Shake", "摇动"),
        ));
        controls.push((
            locale.text("Nap", "小憩"),
            locale.text("Face down", "面朝下"),
        ));
    }
    if profile.controls == ControlLayout::StickS3 {
        controls.push((
            locale.text("Enter download mode", "进入下载模式"),
            locale.text("Hold PWR", "长按 PWR"),
        ));
    }
    controls.push((locale.text("Hardware power off", "硬件关机"), power_off));
    let rows = controls
        .into_iter()
        .map(|(action, gesture)| {
            row()
                .child(div().flex_1().text_sm().child(action))
                .child(div().text_sm().child(gesture))
        })
        .collect();
    panel.child(section(
        locale.text("Device shortcuts", "设备快捷操作"),
        rows,
        cx,
    ))
}

fn preference_row(
    cx: &App,
    label: &'static str,
    detail: Option<&'static str>,
    control: AnyElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_h(px(48.))
        .px_3()
        .py_2()
        .child(div().flex_1().min_w_0().text_sm().child(label).when_some(
            detail,
            |label, detail| {
                label.child(
                    div()
                        .pt_1()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(detail),
                )
            },
        ))
        .child(div().flex_none().child(control))
}

fn preference_toggle(
    cx: &Context<Conversation>,
    id: &'static str,
    label: &'static str,
    detail: &'static str,
    checked: bool,
    disabled: bool,
    action: fn(bool) -> DesktopAction,
) -> Div {
    preference_row(
        cx,
        label,
        Some(detail),
        Switch::new(id)
            .small()
            .checked(checked)
            .disabled(disabled)
            .on_change(cx.listener(move |view, enabled: &bool, window, cx| {
                view.dispatch(action(*enabled), window, cx);
            }))
            .into_any_element(),
    )
}

fn typography(view: &Conversation, cx: &Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let sizes = view.state.config.font_sizes;
    let picker = |label, detail, field: fn(&mut FontSizes) -> &mut u8| {
        let owner = cx.weak_entity();
        let mut current_sizes = sizes;
        let current = *field(&mut current_sizes);
        let button = Button::new(label)
            .small()
            .outline()
            .accessibility_label(label)
            .label(format!("{current} px"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for size in FontSizes::RANGE {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("{size} px"))
                            .checked(size == current)
                            .on_click(move |_, window, cx| {
                                let _ = owner.update(cx, |view, cx| {
                                    let mut sizes = view.state.config.font_sizes;
                                    *field(&mut sizes) = size;
                                    view.dispatch(DesktopAction::SetFontSizes(sizes), window, cx);
                                });
                            }),
                    );
                }
                menu
            });
        preference_row(cx, label, Some(detail), button.into_any_element())
    };
    let heading = row()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .child(locale.text("Font sizes", "字号")),
        )
        .when(sizes != FontSizes::default(), |heading| {
            heading.child(
                Button::new("reset-font-sizes")
                    .small()
                    .ghost()
                    .label(locale.text("Restore defaults", "恢复默认字号"))
                    .on_click(cx.listener(|view, _, window, cx| {
                        view.dispatch(
                            DesktopAction::SetFontSizes(FontSizes::default()),
                            window,
                            cx,
                        );
                    })),
            )
        });
    section_with_heading(
        heading,
        vec![
            picker(
                locale.text("Interface font size", "界面字号"),
                locale.text("Menus, tabs and controls", "菜单、标签和控件"),
                |s| &mut s.interface,
            ),
            picker(
                locale.text("Content font size", "内容字号"),
                locale.text(
                    "Conversation text and Markdown previews",
                    "会话正文与 Markdown 预览",
                ),
                |s| &mut s.content,
            ),
            picker(
                locale.text("Code font size", "代码字号"),
                locale.text(
                    "Inline code, code blocks, source files and diffs",
                    "行内代码、代码块、源文件和差异视图",
                ),
                |s| &mut s.code,
            ),
        ],
        cx,
    )
}

fn interface(panel: Div, view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let config = &view.state.config;

    let row = |label, control| preference_row(cx, label, None, control);
    let entity = cx.weak_entity();
    let current_language = config.language;
    let language = Button::new("language")
        .small()
        .outline()
        .w(px(200.))
        .justify_between()
        .label(current_language.label(locale))
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
            for language in [Language::Auto, Language::Chinese, Language::English] {
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(language.label(locale))
                        .checked(language == current_language)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |view, cx| {
                                view.dispatch(DesktopAction::SetLanguage(language), window, cx);
                            });
                        }),
                );
            }
            menu
        });
    let appearance = div().flex().gap(px(10.)).children(
        [Appearance::System, Appearance::Light, Appearance::Dark]
            .into_iter()
            .enumerate()
            .map(|(index, appearance)| {
                let selected = config.appearance == appearance;
                let accent = super::color(super::palette(cx).accent);
                Button::new(("appearance", index))
                    .ghost()
                    .h_auto()
                    .p_1()
                    .accessibility_label(appearance.label(locale))
                    .selected(selected)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .w(px(APPEARANCE_PREVIEW_WIDTH))
                                    .h(px(64.))
                                    .flex()
                                    .rounded(px(APPEARANCE_PREVIEW_RADIUS))
                                    .border(px(APPEARANCE_PREVIEW_BORDER))
                                    .border_color(if selected { accent } else { cx.theme().border })
                                    .when(appearance != Appearance::Dark, |card| {
                                        card.child(appearance_preview(
                                            &config.themes,
                                            ThemeMode::Light,
                                            appearance == Appearance::System,
                                        ))
                                    })
                                    .when(appearance != Appearance::Light, |card| {
                                        card.child(appearance_preview(
                                            &config.themes,
                                            ThemeMode::Dark,
                                            appearance == Appearance::System,
                                        ))
                                    }),
                            )
                            .child(div().text_xs().child(appearance.label(locale))),
                    )
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.dispatch(DesktopAction::SetAppearance(appearance), window, cx);
                    }))
            }),
    );
    let theme_rows = [ThemeMode::Light, ThemeMode::Dark]
        .into_iter()
        .filter_map(|mode| {
            let choices = crate::theme::BUILTINS
                .iter()
                .filter(move |theme| theme.mode == mode);
            choices.clone().nth(1)?;
            let selected = crate::theme::for_mode(&config.themes, mode);
            let entity = cx.weak_entity();
            let label = if mode.is_dark() {
                locale.text("Dark theme", "深色主题")
            } else {
                locale.text("Light theme", "浅色主题")
            };
            let picker = Button::new(label)
                .small()
                .outline()
                .label(selected.name)
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                    for theme in choices.clone() {
                        let entity = entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new(theme.name)
                                .checked(theme.id == selected.id)
                                .on_click(move |_, window, cx| {
                                    let _ = entity.update(cx, |view, cx| {
                                        view.dispatch(DesktopAction::SetTheme(theme.id), window, cx)
                                    });
                                }),
                        );
                    }
                    menu
                });
            Some(row(label, picker.into_any_element()))
        })
        .collect::<Vec<_>>();
    let input_style = div().flex().gap_1().children(
        [
            (InputStyle::Command, locale.text("Command", "命令行")),
            (InputStyle::Chat, locale.text("Chat", "聊天")),
        ]
        .map(|(style, label)| {
            let selected = config.input_style == style;
            Button::new(label)
                .small()
                .ghost()
                .border_1()
                .selected(selected)
                .when(selected, |button| button.border_color(cx.theme().primary))
                .label(label)
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.dispatch(DesktopAction::SetInputStyle(style), window, cx);
                }))
        }),
    );

    panel
        .child(grouped_rows(
            vec![
                preference_row(
                    cx,
                    locale.text("Language", "语言"),
                    Some(locale.text(
                        "Changes the language of the menu, tray and settings.",
                        "菜单栏、托盘和设置随之切换。",
                    )),
                    language.into_any_element(),
                ),
                preference_row(
                    cx,
                    locale.text("Input style", "输入样式"),
                    Some(locale.text(
                        "Chat pins the input to the bottom. Command puts it in the message flow.",
                        "聊天：输入固定在底部。命令行：输入跟随消息流。",
                    )),
                    input_style.into_any_element(),
                ),
                row(
                    locale.text("Appearance", "外观"),
                    appearance.into_any_element(),
                ),
            ]
            .into_iter()
            .chain(theme_rows)
            .collect(),
            cx,
        ))
        .child(typography(view, cx))
}

fn general(panel: Div, view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let config = &view.state.config;
    let group = |title, rows| section(title, rows, cx);
    let row = |label, control| preference_row(cx, label, None, control);
    let mut sessions = vec![preference_row(
        cx,
        locale.text("Show external sessions", "显示外部会话"),
        Some(locale.text(
            "Applies to all Hosts connected to this client. Meerkat sessions are always shown.",
            "适用于此客户端连接的所有主机，Meerkat 自己的会话始终显示。",
        )),
        Switch::new("external-sessions")
            .small()
            .checked(config.external_sessions.show)
            .on_change(cx.listener(|view, enabled: &bool, window, cx| {
                let mut external = view.state.config.external_sessions;
                external.show = *enabled;
                view.dispatch(DesktopAction::SetExternalSessions(external), window, cx);
            }))
            .into_any_element(),
    )];
    sessions.push(row(
        "Agent",
        div()
            .flex()
            .gap_4()
            .children(
                [
                    locale.text("All sources", "全部来源"),
                    locale.text("Official", "官方"),
                    locale.text("Third-party", "第三方"),
                ]
                .map(|label| {
                    div()
                        .w_20()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label)
                }),
            )
            .into_any_element(),
    ));
    for (provider, agent, sources) in [
        (Provider::Claude, "Claude", config.external_sessions.claude),
        (Provider::Codex, "Codex", config.external_sessions.codex),
        (
            Provider::Antigravity,
            "Antigravity",
            config.external_sessions.antigravity,
        ),
    ] {
        sessions.push(row(
            agent,
            div()
                .flex()
                .gap_4()
                .child(
                    div().w_20().child(
                        gpui_kit::component::checkbox::Checkbox::new(SharedString::from(format!(
                            "{agent}/all"
                        )))
                        .checked(sources.official && sources.third_party)
                        .disabled(!config.external_sessions.show)
                        .on_click(cx.listener(
                            move |view, checked: &bool, window, cx| {
                                let mut external = view.state.config.external_sessions;
                                let sources = match provider {
                                    Provider::Claude => &mut external.claude,
                                    Provider::Codex => &mut external.codex,
                                    Provider::Antigravity => &mut external.antigravity,
                                };
                                sources.official = *checked;
                                sources.third_party = *checked;
                                view.dispatch(
                                    DesktopAction::SetExternalSessions(external),
                                    window,
                                    cx,
                                );
                            },
                        )),
                    ),
                )
                .children(
                    [
                        (true, "official", sources.official),
                        (false, "third-party", sources.third_party),
                    ]
                    .map(|(official, source_key, checked)| {
                        div().w_20().child(
                            Switch::new(SharedString::from(format!("{agent}/{source_key}")))
                                .small()
                                .checked(checked)
                                .disabled(!config.external_sessions.show)
                                .on_change(cx.listener(move |view, enabled: &bool, window, cx| {
                                    let mut external = view.state.config.external_sessions;
                                    let sources = match provider {
                                        Provider::Claude => &mut external.claude,
                                        Provider::Codex => &mut external.codex,
                                        Provider::Antigravity => &mut external.antigravity,
                                    };
                                    if official {
                                        sources.official = *enabled;
                                    } else {
                                        sources.third_party = *enabled;
                                    }
                                    view.dispatch(
                                        DesktopAction::SetExternalSessions(external),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    }),
                )
                .into_any_element(),
        ));
    }
    sessions.insert(
        0,
        preference_row(
            cx,
            locale.text("Session folding", "会话折叠策略"),
            Some(locale.text(
                "Sets which sessions each project group shows by default in the sidebar",
                "设置侧边栏每个项目分组默认展开的会话",
            )),
            div()
                .w_48()
                .child(
                    Select::new(&view.settings_controls.fold_strategy)
                        .id("session-fold-strategy")
                        .small()
                        .accessibility_label(locale.text("Session folding", "会话折叠策略")),
                )
                .into_any_element(),
        ),
    );
    let preference_rows = vec![
        preference_toggle(
            cx,
            "restore",
            locale.text("Restore previous threads at startup", "启动时恢复上次会话"),
            locale.text(
                "Reopens tabs, pane layouts and the selected position",
                "重新打开会话标签，并恢复分屏布局和选中位置",
            ),
            config.restore_sessions,
            false,
            DesktopAction::SetRestoreSessions,
        ),
        preference_toggle(
            cx,
            "show-history",
            locale.text("Show sidebar", "显示侧边栏"),
            locale.text(
                "Conversation history grouped by Host and project, with search and project focus",
                "侧边栏里是会话历史：按主机与项目列出会话，可搜索、聚焦项目",
            ),
            config.show_history,
            false,
            DesktopAction::SetShowHistory,
        ),
    ];
    let mut startup_rows = Vec::new();
    if let Some(login) = view.state.login_item {
        use crate::system::LoginItem;
        startup_rows.push(preference_toggle(
            cx,
            "launch-login",
            locale.text("Open Meerkat at login", "登录时启动 Meerkat"),
            locale.text(
                "Waits in the menu bar and on the desktop without opening the main window",
                "在菜单栏和桌面上待命，不打开主窗口",
            ),
            matches!(login, LoginItem::Enabled | LoginItem::RequiresApproval),
            matches!(login, LoginItem::Unavailable(_)),
            DesktopAction::SetLaunchAtLogin,
        ));
        if login == LoginItem::RequiresApproval {
            startup_rows.push(row(
                locale.text("Login permission", "登录项权限"),
                Button::new("login-permission")
                    .small()
                    .outline()
                    .label(locale.text("Open Login Items settings", "打开登录项设置"))
                    .on_click(|_, _, _| crate::system::open_login_item_settings())
                    .into_any_element(),
            ));
        }
        if let LoginItem::Unavailable(_) = login {
            startup_rows.push(row(
                locale.text("Unavailable", "暂不可用"),
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale.text(
                        "Available in an installed application bundle",
                        "安装正式应用后可用",
                    ))
                    .into_any_element(),
            ));
        }
    }
    panel
        .child(group(locale.text("Window", "窗口"), preference_rows))
        .child(group(locale.text("Sessions", "会话"), sessions))
        .child(group(
            locale.text("Local Host", "本机 Host"),
            vec![
                preference_toggle(
                    cx,
                    "launch-local-host",
                    locale.text(
                        "Start the Host when Meerkat starts",
                        "启动 Meerkat 时启动本机 Host",
                    ),
                    locale.text(
                        "Starts the installed service if it is not running",
                        "已安装但没有运行时拉起",
                    ),
                    config.launch_local_host,
                    false,
                    DesktopAction::SetLaunchLocalHost,
                ),
                preference_toggle(
                    cx,
                    "stop-local-host",
                    locale.text(
                        "Stop the Host when Meerkat quits",
                        "退出 Meerkat 时停止本机 Host",
                    ),
                    locale.text(
                        "Stops running tasks; resume them later from the conversation",
                        "停止 Host 会中断其上运行的任务；之后可在会话中继续。",
                    ),
                    config.stop_local_host_on_quit,
                    false,
                    DesktopAction::SetStopLocalHostOnQuit,
                ),
            ],
        ))
        .when(!startup_rows.is_empty(), |panel| {
            panel.child(group(locale.text("Startup", "启动"), startup_rows))
        })
}

fn notifications(panel: Div, view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let config = &view.state.config;
    let sound_detail = if config.system_notify {
        locale.text(
            "Only when a session needs your attention.",
            "仅在会话需要你处理时播放。",
        )
    } else {
        locale.text(
            "Enable system notifications to set the sound.",
            "开启系统通知后可设置声音。",
        )
    };
    let permission = if config.system_notify {
        locale.text(
            "Managed in system notification settings.",
            "是否允许由系统通知设置决定。",
        )
    } else {
        locale.text(
            "Not requested while notifications are off.",
            "关闭系统通知后不再请求。",
        )
    };
    let rows = vec![
        preference_toggle(
            cx,
            "system-notifications",
            locale.text("System notifications", "系统通知"),
            locale.text(
                "Notify when a background session needs attention, finishes or fails.",
                "后台会话需要处理、完成或失败时通知你。正在查看的会话在窗口内提醒。",
            ),
            config.system_notify,
            false,
            DesktopAction::SetSystemNotifications,
        ),
        preference_toggle(
            cx,
            "notification-sound",
            locale.text("Notification sound", "通知声音"),
            sound_detail,
            config.notify_sound,
            !config.system_notify,
            DesktopAction::SetNotificationSound,
        ),
        preference_row(
            cx,
            locale.text("Notification permissions", "系统通知权限"),
            Some(permission),
            Button::new("system-notification-settings")
                .small()
                .outline()
                .disabled(!config.system_notify)
                .label(locale.text("Open system settings", "打开系统设置"))
                .on_click(cx.listener(|view, _, _, cx| {
                    if let Err(error) = crate::system::open_notification_settings() {
                        view.state.error = Some(error);
                        cx.notify();
                    }
                }))
                .into_any_element(),
        ),
    ];
    panel.child(grouped_rows(rows, cx))
}

fn pet(mut panel: Div, view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let config = &view.state.config;
    let entity = cx.weak_entity();
    let role = Button::new("pet-character")
        .small()
        .outline()
        .w_48()
        .justify_between()
        .label(config.desktop_animation.label(locale))
        .dropdown_menu(move |mut menu, _, cx| {
            for animation in [
                DesktopAnimation::Meerkat,
                DesktopAnimation::Otter,
                DesktopAnimation::Custom,
            ] {
                let Some(owner) = entity.upgrade() else { break };
                let state = &owner.read(cx).state;
                if animation == DesktopAnimation::Custom && !state.custom_pet.available() {
                    continue;
                }
                let selected = state.config.desktop_animation == animation;
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(animation.label(locale))
                        .checked(selected)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |view, cx| {
                                view.dispatch(
                                    DesktopAction::SetDesktopAnimation(animation),
                                    window,
                                    cx,
                                )
                            });
                        }),
                );
            }
            menu
        });
    let preview = div()
        .size(rems(7.))
        .flex_none()
        .rounded_md()
        .when(view.state.custom_pet.has_draft(), |stage| {
            stage.bg(super::color(
                crate::theme::for_mode(
                    &config.themes,
                    if view.settings_controls.preview_dark.get() {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    },
                )
                .palette
                .pet_preview,
            ))
        })
        .child(view.settings_controls.preview.clone());
    panel = panel
        .child(
            card(cx).child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_4()
                    .child(preview)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(div().font_semibold().child(
                                if view.state.custom_pet.has_draft() {
                                    locale.text("Imported preview", "导入预览")
                                } else {
                                    config.desktop_animation.label(locale)
                                },
                            ))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale.text(
                                    "Click to open Meerkat, drag to move, right-click for the menu",
                                    "左键打开 Meerkat，拖动移动位置，右键弹出菜单",
                                )),
                            )
                            .when(view.state.custom_pet.has_draft(), |text| {
                                text.child(
                                    Button::new("preview-background")
                                        .small()
                                        .ghost()
                                        .label(
                                            locale
                                                .text("Switch preview background", "切换预览背景"),
                                        )
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            let dark = view.settings_controls.preview_dark.get();
                                            view.settings_controls.preview_dark.set(!dark);
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            ),
        )
        .child(section(
            locale.text("Display", "显示"),
            vec![
                row()
                    .child(locale.text("Show desktop pet", "显示桌面宠物"))
                    .child(
                        Switch::new("pet-visible")
                            .small()
                            .checked(config.show_desktop)
                            .on_change(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::ToggleDesktop, window, cx)
                            })),
                    ),
                row()
                    .child(locale.text("Animate desktop pet", "播放桌面动画"))
                    .child(
                        Switch::new("pet-animation")
                            .small()
                            .checked(config.animate_desktop)
                            .disabled(!config.show_desktop)
                            .on_change(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::ToggleDesktopAnimation, window, cx)
                            })),
                    ),
                row()
                    .flex_wrap()
                    .child(locale.text("Character", "角色"))
                    .child(role),
            ]
            .into_iter()
            .chain(
                (view.state.custom_pet.effective(config.desktop_animation)
                    != DesktopAnimation::Custom)
                    .then(|| {
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .child(locale.text("Frame rate", "帧率"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(
                                                locale.text("Lower uses less power", "越低越省电"),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .w_40()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(config.fps.to_string())
                                    .child(gpui_kit::component::slider::Slider::new(
                                        &view.settings_controls.fps,
                                    )),
                            )
                    }),
            )
            .chain(Some(
                row()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .child(locale.text("Position", "位置"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale.text(
                                        "Back to the main screen's lower right",
                                        "移回主屏幕右下角",
                                    )),
                            ),
                    )
                    .child(
                        Button::new("reset-pet-position")
                            .small()
                            .outline()
                            .label(locale.text("Reset position", "重置位置"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::ResetDesktopPosition, window, cx)
                            })),
                    ),
            ))
            .collect(),
            cx,
        ));
    let custom = &view.state.custom_pet;
    panel = panel.child(section(
        locale.text("Custom sprite", "自定义精灵"),
        vec![
            row()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(locale.text("Import artwork", "导入素材"))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale.text(
                                    "PNG, APNG, GIF, or numbered PNG frames",
                                    "PNG、APNG、GIF 或带编号的 PNG 序列",
                                )),
                        ),
                )
                .child(
                    Button::new("import-sprite")
                        .outline()
                        .disabled(
                            view.sprite_import.is_some()
                                || view.state.configuration_recovery_pending,
                        )
                        .label(locale.text("Choose files", "选择文件"))
                        .on_click(
                            cx.listener(|view, _, window, cx| view.import_sprite(window, cx)),
                        ),
                )
                .when(custom.has_draft(), |row| {
                    row.child(
                        Button::new("save-sprite")
                            .primary()
                            .disabled(
                                view.state.configuration_load_failed
                                    || view.state.configuration_recovery_pending,
                            )
                            .label(locale.text("Use this pet", "使用这个精灵"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::SaveDesktopSprite, window, cx)
                            })),
                    )
                    .child(
                        Button::new("cancel-sprite")
                            .outline()
                            .label(locale.text("Cancel", "取消"))
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.dispatch(DesktopAction::CancelDesktopSprite, window, cx)
                            })),
                    )
                })
                .when(view.sprite_import.is_some(), |row| {
                    row.child(locale.text("Preparing preview", "正在准备预览"))
                })
                .when(custom.draft_is_sequence(), |row| {
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(locale.text("Sequence frame rate", "序列帧率"))
                            .child(custom.sequence_fps.to_string())
                            .child(div().w_40().child(gpui_kit::component::slider::Slider::new(
                                &view.settings_controls.sequence_fps,
                            ))),
                    )
                })
                .when_some(custom.error.clone(), |row, error| {
                    row.child(div().text_color(cx.theme().danger).child(error))
                }),
        ],
        cx,
    ));
    if config.desktop_animation == DesktopAnimation::Custom && custom.is_animated() {
        use meerkat::custom_sprite::Playback;
        panel = panel.child(
            div()
                .flex()
                .gap_2()
                .children(
                    [
                        (Playback::Loop, locale.text("Loop", "循环")),
                        (Playback::Once, locale.text("Play once", "播放一次")),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (playback, label))| {
                        Button::new(("playback", i))
                            .outline()
                            .selected(config.custom_sprite_playback == playback)
                            .label(label)
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.dispatch(
                                    DesktopAction::SetDesktopSpritePlayback(playback),
                                    window,
                                    cx,
                                );
                            }))
                    }),
                )
                .child(
                    Button::new("play-sprite")
                        .outline()
                        .label(locale.text("Play", "播放"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::PlayDesktopSprite, window, cx)
                        })),
                ),
        );
    }
    panel
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
struct BuddyVolumeControls {
    slider: Entity<gpui_kit::component::slider::SliderState>,
    input: Entity<gpui_kit::component::input::InputState>,
    reported: (Option<u8>, bool),
    device: Option<String>,
    pending: Option<Task<()>>,
    _events: [Subscription; 2],
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl BuddyVolumeControls {
    fn new(window: &mut Window, cx: &mut Context<Conversation>) -> Self {
        use gpui_kit::component::{
            input::{InputEvent, InputState},
            slider::{SliderEvent, SliderState},
        };

        let slider = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.));
        let input = cx.new(|cx| InputState::new(window, cx).min(0.).max(100.));
        let slider_event = cx.subscribe_in(&slider, window, |view, _, event, window, cx| {
            let controls = &mut view.settings_controls.buddy_volume;
            match event {
                SliderEvent::Change(value) => {
                    let volume = value.start().round() as u8;
                    controls.input.update(cx, |input, cx| {
                        input.set_value(volume.to_string(), window, cx);
                    });
                    let Some(device) = controls.device.clone() else {
                        return;
                    };
                    let timer = cx
                        .background_executor()
                        .timer(std::time::Duration::from_millis(150));
                    controls.pending = Some(cx.spawn_in(window, async move |view, cx| {
                        timer.await;
                        let _ = view.update_in(cx, |view, window, cx| {
                            view.settings_controls.buddy_volume.pending.take();
                            view.dispatch(
                                DesktopAction::SetBuddyVolume(device, volume),
                                window,
                                cx,
                            );
                        });
                    }));
                }
                SliderEvent::Release(_) => {}
            }
        });
        let input_event = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let controls = &mut view.settings_controls.buddy_volume;
                let current = controls.slider.read(cx).value().start() as u8;
                let volume = input
                    .read(cx)
                    .value()
                    .parse::<u8>()
                    .ok()
                    .filter(|volume| *volume <= 100)
                    .unwrap_or(current);
                controls.show(volume, window, cx);
                if current != volume
                    && let Some(device) = controls.device.clone()
                {
                    controls.pending.take();
                    view.dispatch(DesktopAction::SetBuddyVolume(device, volume), window, cx);
                }
            }
        });
        Self {
            slider,
            input,
            reported: Default::default(),
            device: None,
            pending: None,
            _events: [slider_event, input_event],
        }
    }

    fn show(&self, value: u8, window: &mut Window, cx: &mut App) {
        let text = value.to_string();
        if self.input.read(cx).value().as_ref() != text {
            self.input
                .update(cx, |input, cx| input.set_value(text, window, cx));
        }
        if self.slider.read(cx).value().start() != f32::from(value) {
            self.slider.update(cx, |slider, cx| {
                slider.set_value(f32::from(value), window, cx)
            });
        }
    }

    fn sync(&mut self, state: &crate::state::State, window: &mut Window, cx: &mut App) {
        let selected = state.buddy.as_ref().and_then(|devices| {
            if devices.adding().is_none() {
                devices.selected()
            } else {
                None
            }
        });
        let device = selected.map(|(id, _)| id);
        if self.device.as_deref() != device {
            self.device = device.map(str::to_owned);
            self.pending.take();
            self.reported = Default::default();
        }
        let reported = selected
            .map(|(_, buddy)| (buddy.volume(), buddy.volume_error()))
            .unwrap_or_default();
        if self.reported != reported {
            self.reported = reported;
            if let Some(volume) = reported.0 {
                if self.pending.is_none() || reported.1 {
                    self.show(volume, window, cx);
                }
            } else {
                self.pending.take();
            }
        }
    }
}

#[derive(Clone)]
struct FoldStrategyOption {
    strategy: SessionFoldStrategy,
    label: &'static str,
}

impl SelectItem for FoldStrategyOption {
    type Value = SessionFoldStrategy;

    fn title(&self) -> SharedString {
        self.label.into()
    }

    fn value(&self) -> &Self::Value {
        &self.strategy
    }
}

fn fold_strategy_options(locale: Locale) -> Vec<FoldStrategyOption> {
    [
        (
            SessionFoldStrategy::Active1Day,
            locale.text("Active in the last day", "最近 1 天活跃"),
        ),
        (
            SessionFoldStrategy::Active3Days,
            locale.text("Active in the last 3 days", "最近 3 天活跃"),
        ),
        (
            SessionFoldStrategy::Active7Days,
            locale.text("Active in the last 7 days", "最近 7 天活跃"),
        ),
        (
            SessionFoldStrategy::Recent5,
            locale.text("Latest 5 sessions", "最近 5 条会话"),
        ),
        (
            SessionFoldStrategy::Recent10,
            locale.text("Latest 10 sessions", "最近 10 条会话"),
        ),
        (
            SessionFoldStrategy::Recent20,
            locale.text("Latest 20 sessions", "最近 20 条会话"),
        ),
    ]
    .into_iter()
    .map(|(strategy, label)| FoldStrategyOption { strategy, label })
    .collect()
}

pub(super) struct Controls {
    pub(super) project_rename: Option<super::project_workspaces::InlineRename>,
    preview: Entity<super::settings_preview::Preview>,
    preview_dark: std::cell::Cell<bool>,
    fps: Entity<gpui_kit::component::slider::SliderState>,
    sequence_fps: Entity<gpui_kit::component::slider::SliderState>,
    fold_strategy: Entity<SelectState<Vec<FoldStrategyOption>>>,
    fold_locale: Locale,
    _fold_event: Subscription,
    _events: [Subscription; 2],
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    buddy_volume: BuddyVolumeControls,
}
impl Controls {
    pub(super) fn new(
        state: &crate::state::State,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) -> Self {
        use gpui_kit::component::slider::{SliderEvent, SliderState};
        let fps = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(30.)
                .step(1.)
                .default_value(state.config.fps as f32)
        });
        let sequence_fps = cx.new(|_| {
            SliderState::new()
                .min(1.)
                .max(30.)
                .step(1.)
                .default_value(state.custom_pet.sequence_fps.clamp(1, 30) as f32)
        });
        let events = [(&fps, false), (&sequence_fps, true)].map(|(slider, sequence)| {
            cx.subscribe_in(slider, window, move |view, _, event, window, cx| {
                if let SliderEvent::Change(value) = event {
                    let value = value.start().round() as u32;
                    view.dispatch(
                        if sequence {
                            DesktopAction::SetDesktopSpriteFps(value)
                        } else {
                            DesktopAction::SetDesktopFps(value)
                        },
                        window,
                        cx,
                    );
                }
            })
        });
        let fold_locale = state.locale();
        let fold_options = fold_strategy_options(fold_locale);
        let fold_index = fold_options
            .iter()
            .position(|option| option.strategy == state.config.session_fold_strategy)
            .map(|index| IndexPath::default().row(index));
        let fold_strategy = cx.new(|cx| SelectState::new(fold_options, fold_index, window, cx));
        let fold_event = cx.subscribe_in(&fold_strategy, window, |view, _, event, window, cx| {
            if let SelectEvent::Confirm(Some(strategy)) = event {
                view.dispatch(DesktopAction::SetSessionFoldStrategy(*strategy), window, cx);
            }
        });
        let preview = cx.new(|cx| super::settings_preview::Preview::new(window, cx));
        preview.update(cx, |preview, cx| preview.sync(state, window, cx));
        Self {
            project_rename: None,
            preview,
            preview_dark: std::cell::Cell::new(cx.theme().mode.is_dark()),
            fps,
            sequence_fps,
            fold_strategy,
            fold_locale,
            _fold_event: fold_event,
            _events: events,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            buddy_volume: BuddyVolumeControls::new(window, cx),
        }
    }
    pub(super) fn sync(&mut self, state: &crate::state::State, window: &mut Window, cx: &mut App) {
        if self
            .project_rename
            .as_ref()
            .is_some_and(|rename| !rename.applies(state))
        {
            self.project_rename = None;
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        self.buddy_volume.sync(state, window, cx);
        let locale = state.locale();
        if self.fold_locale != locale {
            self.fold_locale = locale;
            self.fold_strategy.update(cx, |select, cx| {
                select.set_items(fold_strategy_options(locale), window, cx);
            });
        }
        if self.fold_strategy.read(cx).selected_value() != Some(&state.config.session_fold_strategy)
        {
            self.fold_strategy.update(cx, |select, cx| {
                select.set_selected_value(&state.config.session_fold_strategy, window, cx);
            });
        }
        self.preview
            .update(cx, |preview, cx| preview.sync(state, window, cx));
        for (slider, value) in [
            (&self.fps, state.config.fps),
            (
                &self.sequence_fps,
                state.custom_pet.sequence_fps.clamp(1, 30),
            ),
        ] {
            if slider.read(cx).value().start() != value as f32 {
                slider.update(cx, |slider, cx| slider.set_value(value as f32, window, cx));
            }
        }
    }
}

pub(super) fn configuration_reset(view: &Conversation, cx: &mut Context<Conversation>) -> Div {
    let locale = view.state.locale();
    let panel = div().flex().flex_col().gap_2().text_sm();
    if view.state.configuration_recovery_pending {
        return panel.child(locale.text("Resetting settings", "正在重置设置"));
    }
    panel
        .child(locale.text(
            "Settings could not be read. Reset to defaults? Remote hosts will need to be paired again.",
            "无法读取配置。是否重置为默认设置？重置后需要重新配对远程主机。",
        ))
        .child(locale.text(
            "To keep your settings, quit, edit the file below, and reopen Meerkat.",
            "如需保留原配置，请退出，手动修改下方文件，再重新打开 Meerkat。",
        ))
        .child(display_path(&view.state.config_path))
        .when_some(view.state.error.clone(), |panel, error| panel.child(error))
        .child(
            div().flex().gap_2()
                .child(
                    Button::new("decline-reset-config")
                        .outline()
                        .label(locale.text("No, quit", "否，退出"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::Quit, window, cx)
                        })),
                )
                .child(
                    Button::new("reset-config")
                        .danger()
                        .label(locale.text("Yes, reset to defaults", "是，重置为默认设置"))
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.dispatch(DesktopAction::ResetConfiguration, window, cx)
                        })),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::DesktopAction;
    use crate::state::fixtures;

    #[cfg(debug_assertions)]
    #[gpui_kit::test]
    fn about_build_badge_sits_beside_the_version(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::*;
        struct Header(meerkat_presentation::language::Locale);
        impl Render for Header {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .w(px(400.))
                    .child(super::about_header(self.0, black(), white()))
            }
        }
        for locale in [super::Locale::Chinese, super::Locale::English] {
            let (_, window) = cx.add_window_view(|_, _| Header(locale));
            let version = window.debug_bounds("about-version").unwrap();
            let badge = window.debug_bounds("about-build").unwrap();
            assert!(
                badge.left() >= version.right(),
                "{locale:?}: {version:?}, {badge:?}"
            );
            assert!(badge.top() < version.bottom() && version.top() < badge.bottom());
        }
    }

    #[cfg(all(debug_assertions, any(target_os = "macos", target_os = "windows")))]
    #[gpui_kit::test]
    fn buddy_hint_wraps_inside_the_card(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{Context, InteractiveElement, IntoElement, ParentElement, Render, Styled};
        use gpui_kit::{Window, div, px};

        struct Hints;

        impl Render for Hints {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(320.)).flex().flex_col().children([
                    super::buddy_hint_row("Turn on your Buddy and bring it nearby. If it shows a pairing countdown and this is the same computer, press B once on the Buddy, then reconnect here.")
                        .debug_selector(|| "english-hint".into()),
                    super::buddy_hint_row("请打开 Buddy 并放在电脑旁。若设备正在倒计时，而这就是之前连接的电脑，请先在设备上短按 B 退出倒计时，再点「重新连接」。")
                        .debug_selector(|| "chinese-hint".into()),
                ])
            }
        }

        let (_, window) = cx.add_window_view(|_, _| Hints);
        for selector in ["english-hint", "chinese-hint"] {
            let bounds = window.debug_bounds(selector).unwrap();
            assert!(bounds.size.height > px(44.), "{selector}: {bounds:?}");
        }
    }

    #[test]
    fn pet_preferences_are_bounded_and_wait_for_configuration_recovery() {
        let (mut state, _dir) = fixtures::listing(vec![], vec![]);
        state.apply(DesktopAction::SetDesktopFps(0));
        assert_eq!(state.config.fps, 1);
        state.apply(DesktopAction::SetDesktopFps(99));
        assert_eq!(state.config.fps, 30);
        state.apply(DesktopAction::SetTrayStatus(
            meerkat::config::Status::Working,
        ));
        assert_eq!(state.config.status, meerkat::config::Status::Working);
        state.configuration_recovery_pending = true;
        state.apply(DesktopAction::SetDesktopFps(12));
        state.apply(DesktopAction::SetTrayStatus(meerkat::config::Status::Error));
        assert_eq!(state.config.fps, 30);
        assert_eq!(state.config.status, meerkat::config::Status::Working);
    }
}
