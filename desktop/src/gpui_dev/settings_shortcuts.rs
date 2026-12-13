//! Readonly reference for workspace and conversation keyboard shortcuts.
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use meerkat_presentation::language::Locale;

use super::settings::{row, section};

pub(super) fn render(mut panel: Div, locale: Locale, cx: &App) -> Div {
    panel = panel.child(
        div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(locale.text(
                "Current keyboard shortcuts. Custom bindings are not available yet.",
                "当前可用的快捷键，暂不支持自定义绑定。",
            )),
    );
    let mut groups = Vec::new();
    append_section(&mut groups, cx, locale.text("General", "通用"), |ui| {
        entry(
            ui,
            locale.text("Open Settings", "打开设置"),
            command(","),
            if cfg!(target_os = "macos") {
                locale.text(
                    "Also in the menu bar's Meerkat menu",
                    "也在菜单栏的 Meerkat 菜单中",
                )
            } else {
                locale.text("In the main window", "主窗口中")
            },
        );
    });
    append_section(&mut groups, cx, locale.text("Threads", "会话"), |ui| {
        entry(
            ui,
            locale.text("Search center", "搜索中心"),
            command("P"),
            locale.text(
                "Recent threads, or the history (Tab); search by title or project, ↑ ↓ to \
                 choose, Enter to open in a new tab",
                "最近会话，或历史（Tab 切换）；按标题或项目搜索，↑ ↓ 选择，Enter 新标签打开",
            ),
        );
        entry(
            ui,
            locale.text("Collapse / expand sidebar", "折叠 / 展开侧边栏"),
            command("B"),
            locale.text(
                "Once Settings → General shows the sidebar",
                "在 设置 → 通用 中打开侧边栏后",
            ),
        );
        for (label, key) in [
            (locale.text("Show projects", "显示项目"), "1"),
            (locale.text("Show workspaces", "显示工作区"), "2"),
        ] {
            let modifier = if cfg!(target_os = "macos") {
                "Option"
            } else {
                "Alt"
            };
            entry(
                ui,
                label,
                command(&format!("{modifier}+{key}")),
                locale.text("Opens the sidebar in this view", "展开侧边栏并切换到此视图"),
            );
        }
        entry(
            ui,
            locale.text("Search threads", "搜索会话"),
            command("K"),
            locale.text(
                "Focuses the sidebar's search field, unfolding it first; without the sidebar, \
                 opens the search center's history",
                "聚焦侧栏的搜索框，侧栏折叠时先展开；没有侧栏时打开搜索中心的“历史”",
            ),
        );
        entry(
            ui,
            locale.text("Find in conversation", "在会话中查找"),
            command("F"),
            locale.text(
                "In the main window, while a conversation shows",
                "主窗口显示会话时",
            ),
        );
    });
    append_section(&mut groups, cx, locale.text("Tabs", "标签"), |ui| {
        let mac = cfg!(target_os = "macos");
        entry(
            ui,
            locale.text("New Thread", "新会话"),
            command("T"),
            locale.text(
                "In a new tab; or the “+” after the tabs",
                "在新标签中打开；也可点标签后的“+”",
            ),
        );
        entry(
            ui,
            locale.text("Close tab", "关闭标签"),
            command("W"),
            locale.text(
                "Closes the pane selected; the tab with its last pane",
                "关闭选中的 pane；只剩一个 pane 时关闭整个标签",
            ),
        );
        entry(
            ui,
            locale.text("Reopen closed tab", "重新打开关闭的标签"),
            command("Shift+T"),
            locale.text("In the main window", "主窗口中"),
        );
        entry(
            ui,
            locale.text("Next / previous tab", "下一个 / 上一个标签"),
            "Ctrl+Tab / Ctrl+Shift+Tab".into(),
            if mac {
                locale.text(
                    "Also Cmd+Shift+] / [, or Ctrl+PgDn / PgUp",
                    "也可用 Cmd+Shift+] / [ 或 Ctrl+PgDn / PgUp",
                )
            } else {
                locale.text(
                    "Also Ctrl+Shift+] / [, or Ctrl+PgDn / PgUp",
                    "也可用 Ctrl+Shift+] / [ 或 Ctrl+PgDn / PgUp",
                )
            },
        );
        entry(
            ui,
            locale.text("Show tab 1–8", "切到第 1–8 个标签"),
            command("1…8"),
            locale.text("While tabs show", "有标签时"),
        );
        entry(
            ui,
            locale.text("Show the last tab", "切到最后一个标签"),
            command("9"),
            locale.text("While tabs show", "有标签时"),
        );
        entry(
            ui,
            locale.text("Search tabs", "搜索标签"),
            command("Shift+A"),
            locale.text(
                "From two tabs on: filter them by title, project or Host",
                "两个及以上标签时：按标题、项目或主机过滤",
            ),
        );
        entry(
            ui,
            locale.text("Mission Control", "Mission Control"),
            command("Shift+M"),
            locale.text(
                "Opens / closes Mission Control; Esc goes back",
                "打开 / 关闭 Mission Control；Esc 返回",
            ),
        );
    });
    append_section(&mut groups, cx, locale.text("Panes", "Pane"), |ui| {
        entry(
            ui,
            locale.text("Split pane right", "向右分割面板"),
            command("D"),
            locale.text(
                "Opens a new thread beside the selected pane",
                "在选中 pane 的右侧打开新会话",
            ),
        );
        entry(
            ui,
            locale.text("Split pane down", "向下分割面板"),
            command("Shift+D"),
            locale.text(
                "Opens a new thread below the selected pane",
                "在选中 pane 的下方打开新会话",
            ),
        );
        let mac = cfg!(target_os = "macos");
        entry(
            ui,
            locale.text("Select the pane beside", "选中相邻 pane"),
            if mac {
                "Cmd+Option+← → ↑ ↓".into()
            } else {
                "Ctrl+Alt+← → ↑ ↓".into()
            },
            locale.text(
                "In a split tab; stops at the edge",
                "标签拆分后；到边缘不循环",
            ),
        );
        entry(
            ui,
            locale.text("Resize the pane selected", "调整选中 pane 的大小"),
            if mac {
                "Ctrl+Cmd+← → ↑ ↓".into()
            } else {
                "Ctrl+Alt+Shift+← → ↑ ↓".into()
            },
            locale.text(
                "Moves the divider nearest it by 5%",
                "把离它最近的分隔线移动 5%",
            ),
        );
        entry(
            ui,
            locale.text("Close pane", "关闭 pane"),
            command("W"),
            locale.text(
                "The tab closes with its last pane",
                "最后一个 pane 关闭时标签一并关闭",
            ),
        );
    });
    append_section(
        &mut groups,
        cx,
        locale.text("Message input", "消息输入"),
        |ui| {
            entry(
                ui,
                locale.text("Send message", "发送消息"),
                "Enter".into(),
                locale.text("While no turn is running", "当前没有正在执行的回复时"),
            );
            entry(
                ui,
                locale.text("Send message (alternative)", "发送消息（另一按键）"),
                command("Enter"),
                locale.text("While no turn is running", "当前没有正在执行的回复时"),
            );
            entry(
                ui,
                locale.text("New line", "换行"),
                "Shift+Enter".into(),
                locale.text("In the message input", "消息输入框中"),
            );
            entry(
                ui,
                locale.text("Queue message", "消息排队"),
                "Enter".into(),
                locale.text("While a turn is running", "正在执行回复时"),
            );
            let steer = if cfg!(target_os = "macos") {
                "Cmd+Enter / Ctrl+Enter"
            } else {
                "Ctrl+Enter"
            };
            entry(
                ui,
                locale.text("Steer current turn", "引导当前回复"),
                steer.into(),
                locale.text("While a turn is running", "正在执行回复时"),
            );
        },
    );
    append_section(&mut groups, cx, locale.text("Find bar", "查找栏"), |ui| {
        entry(
            ui,
            locale.text("Next / previous match", "下一个 / 上一个匹配"),
            "Enter / Shift+Enter".into(),
            locale.text("In the find field", "查找输入框中"),
        );
        entry(
            ui,
            locale.text(
                "Next / previous match (alternative)",
                "下一个 / 上一个匹配（另一按键）",
            ),
            format!("{} / Shift+{}", command("G"), command("G")),
            locale.text("While the find bar is open", "查找栏打开时"),
        );
        entry(
            ui,
            locale.text("Close find bar", "关闭查找栏"),
            "Esc".into(),
            locale.text(
                "In the find field, or when no input has focus",
                "查找输入框中，或没有输入框聚焦时",
            ),
        );
    });
    append_section(
        &mut groups,
        cx,
        locale.text("Other panels", "其他面板"),
        |ui| {
            entry(
                ui,
                locale.text("Close image viewer", "关闭图片查看器"),
                "Esc".into(),
                locale.text("While viewing an image", "查看图片时"),
            );
            entry(
                ui,
                locale.text("Close details panel", "关闭详情面板"),
                "Esc".into(),
                locale.text(
                    "When no input has focus and no popup or find bar is open",
                    "输入框未聚焦，且没有弹出层或查找栏时",
                ),
            );
        },
    );
    panel.children(groups)
}

fn command(key: &str) -> String {
    format!(
        "{}+{key}",
        if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        }
    )
}

fn append_section(
    groups: &mut Vec<Div>,
    cx: &App,
    title: &str,
    contents: impl FnOnce(&mut Entries<'_>),
) {
    let mut entries = Entries {
        rows: Vec::new(),
        cx,
    };
    contents(&mut entries);
    groups.push(section(title.to_owned(), entries.rows, cx));
}

struct Entries<'a> {
    rows: Vec<Div>,
    cx: &'a App,
}

fn entry(entries: &mut Entries<'_>, action: &str, keys: String, context: &str) {
    let cx = entries.cx;
    let mut caps = div().flex().flex_wrap().items_center().gap_1().max_w_full();
    for (alternative_ix, alternative) in keys.split(" / ").enumerate() {
        if alternative_ix > 0 {
            caps = caps.child(div().text_color(cx.theme().muted_foreground).child("/"));
        }
        let mut chord = div().flex().flex_wrap().items_center().gap_1();
        for key in alternative.split('+').flat_map(str::split_whitespace) {
            let label = if cfg!(target_os = "macos") {
                match key {
                    "Cmd" => "⌘",
                    "Shift" => "⇧",
                    "Ctrl" => "⌃",
                    "Option" => "⌥",
                    "Enter" => "↩",
                    "Esc" => "esc",
                    other => other,
                }
            } else {
                key
            };
            chord = chord.child(
                div()
                    .flex_shrink_0()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .px_1()
                    .py_0p5()
                    .text_xs()
                    .child(label.to_owned()),
            );
        }
        caps = caps.child(chord);
    }
    entries.rows.push(
        row()
            .flex_wrap()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_sm().child(action.to_owned()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(context.to_owned()),
                    ),
            )
            .child(caps),
    );
}
