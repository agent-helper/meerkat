//! Host-backed file previews and run details. State owns requests and operations;
//! this module retains only scroll/selection state and projections for visible rows.
use super::Conversation;
use crate::gpui_dev::monospace_font;
use crate::{
    state::{Panel, Preview, PreviewContent, State},
    system::{App as OpenerApp, Opener},
    tray::Action,
    ui_support::{panel::DiffRow, preview, progress},
};
use gpui_kit::{
    base::{SelectableText, TestSupportExt, TextSelectionHandle},
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, WindowExt,
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
        scroll::{ScrollableElement, Scrollbar},
        text::TextView,
    },
    prelude::FluentBuilder,
    *,
};
use meerkat_presentation::{highlight::Token, language::Locale, links::Lines};
use meerkat_protocol::view::{FileChange, FileChangeKind, SubagentDetails};
use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc, sync::Arc};

pub(super) struct PanelUi {
    request: Option<(u64, bool)>,
    preview: Option<Arc<Preview>>,
    starts: Rc<Vec<usize>>,
    widest_line: Option<usize>,
    code_scroll: UniformListScrollHandle,
    selection: Option<TextSelectionHandle>,
    image: Option<Arc<gpui_kit::Image>>,
    app_icons: Vec<(Opener, Arc<RenderImage>)>,
    files: FileDiffUi,
    agents: Rc<Vec<SubagentDetails>>,
    agent_rows: Rc<Vec<usize>>,
    collapsed_agents: HashSet<u8>,
    agent_scroll: ListState,
    agent_focus: Option<String>,
    summaries: Rc<RefCell<HashSet<String>>>,
    clock: super::progress::Clock,
}

impl Default for PanelUi {
    fn default() -> Self {
        Self {
            request: None,
            preview: None,
            starts: Rc::default(),
            widest_line: None,
            code_scroll: UniformListScrollHandle::new(),
            selection: None,
            image: None,
            app_icons: Vec::new(),
            files: FileDiffUi::default(),
            agents: Rc::default(),
            agent_rows: Rc::default(),
            collapsed_agents: HashSet::new(),
            agent_scroll: ListState::new(0, ListAlignment::Top, px(100.)),
            agent_focus: None,
            summaries: Rc::default(),
            clock: Default::default(),
        }
    }
}

enum FileDiffRow {
    Heading(usize),
    Rename(usize),
    Truncated,
    Unavailable(usize),
    Hunk(DiffRow),
}

#[derive(Default)]
struct FileDiffDocument {
    files: Vec<FileChange>,
    cwd: String,
    rows: Vec<FileDiffRow>,
    widest_row: Option<usize>,
}

struct FileDiffUi {
    document: Rc<FileDiffDocument>,
    scroll: UniformListScrollHandle,
}

impl Default for FileDiffUi {
    fn default() -> Self {
        Self {
            document: Rc::default(),
            scroll: UniformListScrollHandle::new(),
        }
    }
}

impl FileDiffUi {
    fn sync(&mut self, files: &[FileChange], cwd: &str) {
        if self.document.files == files && self.document.cwd == cwd {
            return;
        }

        let mut rows = Vec::new();
        for (index, file) in files.iter().enumerate() {
            rows.push(FileDiffRow::Heading(index));
            if file.from.is_some() {
                rows.push(FileDiffRow::Rename(index));
            }
            if file.truncated {
                rows.push(FileDiffRow::Truncated);
            }
            if file.hunks.is_empty() {
                rows.push(FileDiffRow::Unavailable(index));
            } else {
                rows.extend(
                    crate::ui_support::panel::diff_rows(file)
                        .into_iter()
                        .map(FileDiffRow::Hunk),
                );
            }
        }
        let widest_row = rows
            .iter()
            .enumerate()
            .max_by_key(|(_, row)| match row {
                FileDiffRow::Heading(index) => {
                    let file = &files[*index];
                    progress::shown_path(&file.path, cwd).chars().count()
                        + file.added.to_string().len()
                        + file.removed.to_string().len()
                        + 6
                }
                FileDiffRow::Rename(index) => {
                    let file = &files[*index];
                    progress::shown_path(&file.path, cwd).chars().count()
                        + progress::shown_path(file.from.as_deref().unwrap_or_default(), cwd)
                            .chars()
                            .count()
                        + 3
                }
                FileDiffRow::Hunk(DiffRow::Line { text, .. }) => {
                    short_line(text).chars().count() + 10
                }
                _ => 40,
            })
            .map(|(index, _)| index);
        self.document = Rc::new(FileDiffDocument {
            files: files.to_vec(),
            cwd: cwd.to_owned(),
            rows,
            widest_row,
        });
        self.scroll = UniformListScrollHandle::new();
    }
}

impl PanelUi {
    pub(super) fn set_app_icons(&mut self, apps: &[OpenerApp]) {
        self.app_icons = apps
            .iter()
            .filter_map(|app| {
                let mut pixels = app.icon.clone()?;
                // RenderImage expects BGRA pixels.
                for pixel in pixels.pixels_mut() {
                    pixel.0.swap(0, 2);
                }
                Some((
                    app.opener,
                    Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                ))
            })
            .collect();
    }

    fn load_preview(&mut self, open: &crate::state::PreviewPanel, cx: &mut App) {
        self.request = Some((open.request, open.source));
        self.preview = open.preview.clone();
        self.starts = Rc::new(open.line_starts.clone());
        let text = open.preview.as_deref().and_then(preview_text).unwrap_or("");
        self.widest_line = preview::widest_line(text, &self.starts);
        self.code_scroll = UniformListScrollHandle::new();
        self.selection = Some(TextSelectionHandle::new(text.to_owned(), cx));
        self.code_scroll.scroll_to_item(
            linked_row(
                open.preview.as_deref().and_then(|p| p.lines),
                self.starts.len(),
            ),
            ScrollStrategy::Top,
        );
        self.image = open.preview.as_deref().and_then(|p| match &p.content {
            PreviewContent::Image(Some(image)) => image.data.as_ref().and_then(|data| {
                Some(Arc::new(gpui_kit::Image::from_bytes(
                    ImageFormat::from_mime_type(data.media_type)?,
                    data.bytes.to_vec(),
                )))
            }),
            _ => None,
        });
    }

    pub(super) fn sync(&mut self, state: &State, cx: &mut App) {
        match &state.panel {
            Some(Panel::Preview(open)) => {
                let changed = self.request != Some((open.request, open.source))
                    || match (&self.preview, &open.preview) {
                        (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
                        (None, None) => false,
                        _ => true,
                    };
                if changed {
                    self.load_preview(open, cx);
                }
            }
            _ => {
                self.request = None;
                self.preview = None;
                self.image = None;
                self.selection = None;
            }
        }
        let (files, cwd) = match &state.panel {
            Some(Panel::Files { files }) => (files.as_slice(), state.shown_cwd()),
            _ => (&[][..], ""),
        };
        self.files.sync(files, cwd);
        if let Some(Panel::Agents { focus }) = &state.panel {
            let agents = state.transcript().map_or_else(Vec::new, |transcript| {
                ordered_agents(progress::agents(&transcript).cloned().collect())
            });
            if *self.agents != agents {
                self.rebuild_agent_rows(Rc::new(agents), None);
            }
            if self.agent_focus != *focus {
                if let Some(index) = focus.as_ref().and_then(|id| {
                    self.agents
                        .iter()
                        .position(|agent| agent.tool_use_id == *id)
                }) {
                    let group = agent_group(&self.agents[index]);
                    if self.collapsed_agents.remove(&group) {
                        self.rebuild_agent_rows(self.agents.clone(), Some(group));
                    }
                    let index = self
                        .agent_rows
                        .iter()
                        .position(|row| *row == index)
                        .unwrap_or(0);
                    self.agent_scroll.scroll_to(ListOffset {
                        item_ix: index,
                        offset_in_item: px(0.),
                    });
                    self.agent_focus = focus.clone();
                }
                if focus.is_none() {
                    self.agent_focus = None;
                }
            }
        } else {
            self.agent_focus = None;
            self.agents = Rc::default();
            self.agent_rows = Rc::default();
        }
    }

    fn rebuild_agent_rows(&mut self, agents: Rc<Vec<SubagentDetails>>, changed_group: Option<u8>) {
        let offset = self.agent_scroll.logical_scroll_top();
        let anchor = self.agent_rows.get(offset.item_ix).map(|index| {
            let agent = &self.agents[*index];
            (agent.tool_use_id.clone(), agent_group(agent))
        });
        let rows = visible_agents(&agents, &self.collapsed_agents);
        if self.agent_rows.is_empty() {
            // A newly opened panel has no retained reading position or measurements.
            self.agent_scroll
                .reset_with_uniform_height(rows.len(), px(100.));
        } else {
            let shared = self.agent_rows.len().min(rows.len());
            if self.agent_rows.len() != rows.len() {
                self.agent_scroll
                    .splice(shared..self.agent_rows.len(), rows.len() - shared);
            }
            for (position, index) in rows.iter().enumerate().take(shared) {
                let old_index = self.agent_rows[position];
                let old = &self.agents[old_index];
                let next = &agents[*index];
                let old_head =
                    old_index == 0 || agent_group(&self.agents[old_index - 1]) != agent_group(old);
                let new_head = *index == 0 || agent_group(&agents[*index - 1]) != agent_group(next);
                if old != next || old_head != new_head || changed_group == Some(agent_group(next)) {
                    self.agent_scroll.remeasure_items(position..position + 1);
                }
            }
            if let Some((id, group)) = anchor {
                // Sorting moves completed agents into another group. Follow the card,
                // retaining the offset within it, rather than the old numeric row.
                let exact = rows
                    .iter()
                    .position(|index| agents[*index].tool_use_id == id);
                let replacement = exact.or_else(|| {
                    rows.iter()
                        .position(|index| agent_group(&agents[*index]) == group)
                });
                if let Some(item_ix) = replacement
                    .or_else(|| (!rows.is_empty()).then(|| offset.item_ix.min(rows.len() - 1)))
                {
                    self.agent_scroll.scroll_to(ListOffset {
                        item_ix,
                        offset_in_item: if exact.is_some() {
                            offset.offset_in_item
                        } else {
                            px(0.)
                        },
                    });
                }
            }
        }
        self.agents = agents;
        self.agent_rows = Rc::new(rows);
    }

    fn toggle_agent_group(&mut self, group: u8) {
        if !self.collapsed_agents.remove(&group) {
            self.collapsed_agents.insert(group);
        }
        self.rebuild_agent_rows(self.agents.clone(), Some(group));
    }
}

fn agent_group(agent: &SubagentDetails) -> u8 {
    match progress::agent_state(agent) {
        progress::AgentState::Running => 0,
        progress::AgentState::Finished(_) => 1,
        progress::AgentState::Unknown => 2,
    }
}

fn visible_agents(agents: &[SubagentDetails], collapsed: &HashSet<u8>) -> Vec<usize> {
    agents
        .iter()
        .enumerate()
        .filter_map(|(index, agent)| {
            let group = agent_group(agent);
            let first = index == 0 || agent_group(&agents[index - 1]) != group;
            (first || !collapsed.contains(&group)).then_some(index)
        })
        .collect()
}

fn preview_text(preview: &Preview) -> Option<&str> {
    match &preview.content {
        PreviewContent::Markdown { text, .. } | PreviewContent::Text { text, .. } => Some(text),
        _ => None,
    }
}

fn linked_row(lines: Option<Lines>, count: usize) -> usize {
    lines.map_or(0, |lines| {
        lines.start.saturating_sub(4).min(count.saturating_sub(1))
    })
}

fn ordered_agents(agents: Vec<SubagentDetails>) -> Vec<SubagentDetails> {
    use progress::AgentState;
    let mut running = Vec::new();
    let mut finished = Vec::new();
    let mut unknown = Vec::new();
    for agent in agents {
        match progress::agent_state(&agent) {
            AgentState::Running => running.push(agent),
            AgentState::Finished(_) => finished.push(agent),
            AgentState::Unknown => unknown.push(agent),
        }
    }
    running.reverse();
    finished.reverse();
    running.into_iter().chain(finished).chain(unknown).collect()
}

fn command(id: impl Into<ElementId>, action: Action, cx: &Context<Conversation>) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .on_click(cx.listener(move |view, _, window, cx| {
            view.dispatch(action.clone(), window, cx);
        }))
}

/// The parent owns narrow/expanded placement; the panel fills its allotted space.
pub(super) fn render(view: &Conversation, cx: &mut Context<Conversation>) -> Option<AnyElement> {
    let panel = view.state.panel.as_ref()?;
    let locale = view.state.locale();
    let mut header = div()
        .flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_2()
        .flex_wrap()
        .border_b_1()
        .border_color(cx.theme().border);
    let title = match panel {
        Panel::Preview(open) => div().child(preview::title(open, view.state.shown_cwd()).0),
        Panel::Files { .. } => div().child(locale.text("File changes", "文件变更")),
        Panel::Agents { .. } => div().child(locale.text("Background agents", "后台 Agent")),
    };
    header = header.child(
        title
            .flex_1()
            .min_w_0()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .truncate(),
    );
    if let Panel::Files { .. } = panel {
        let document = view.panel_ui.files.document.clone();
        header = header.child(
            Button::new("open-diff-dialog")
                .small()
                .ghost()
                .label(locale.text("Open in dialog", "弹出查看"))
                .on_click(move |_, window, cx| {
                    open_diff_dialog(document.clone(), locale, window, cx);
                }),
        );
    }
    if let Panel::Preview(open) = panel {
        if !open.back.is_empty() {
            header = header.child(
                command("preview-back", Action::PreviewBack, cx).label(locale.text("Back", "返回")),
            );
        }
        if let Some(preview) = &open.preview {
            if matches!(preview.content, PreviewContent::Markdown { .. }) {
                header = header.child(
                    command("preview-source", Action::TogglePreviewSource, cx).label(
                        if open.source {
                            locale.text("Rendered", "渲染")
                        } else {
                            locale.text("Source", "源码")
                        },
                    ),
                );
            }
            if view.state.is_local(&open.host_id) {
                header = header.children(open_controls(view, preview, cx));
            }
        }
        let label = locale.text("Open preview in dialog", "弹出文件预览");
        let ready = open
            .preview
            .as_ref()
            .is_some_and(|p| !matches!(p.content, PreviewContent::Image(None)));
        header = header.child(
            Button::new("open-preview-dialog")
                .small()
                .ghost()
                .icon(gpui_kit::assets::IconName::SquareArrowOutUpRight)
                .tooltip(label)
                .accessibility_label(label)
                .disabled(!ready)
                .on_click(cx.listener(|view, _, window, cx| {
                    let Some(Panel::Preview(open)) = &view.state.panel else {
                        return;
                    };
                    let title = preview::title(open, view.state.shown_cwd()).0;
                    open_preview_dialog(
                        open.clone(),
                        title,
                        view.state.locale(),
                        cx.weak_entity(),
                        window,
                        cx,
                    );
                })),
        );
        let expanded = view.state.preview_expanded;
        let (icon, label) = if expanded {
            (
                IconName::Minimize,
                locale.text("Restore preview", "还原预览"),
            )
        } else {
            (
                IconName::Maximize,
                locale.text("Expand preview", "展开预览"),
            )
        };
        header = header.child(
            command("preview-expand", Action::SetPreviewExpanded(!expanded), cx)
                .icon(icon)
                .tooltip(label)
                .accessibility_label(label),
        );
    }
    header = header.child(
        Button::new("close-panel")
            .small()
            .ghost()
            .icon(IconName::Close)
            .tooltip_with_action(
                locale.text("Close", "关闭"),
                &super::WorkspaceCommand::CloseFind,
                Some("MeerkatWorkspace"),
            )
            .accessibility_label(locale.text("Close panel", "关闭详情面板"))
            .on_click(
                cx.listener(|view, _, window, cx| view.dispatch(Action::ClosePanel, window, cx)),
            ),
    );
    let mut body = div()
        .id("conversation-details")
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .min_h_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .bg(super::color(super::palette(cx).sidebar))
        .child(header);
    if let Some(error) = &view.state.editor_error {
        body = body.child(
            div()
                .px_3()
                .py_2()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(error.clone()),
        );
    }
    body = body.child(match panel {
        Panel::Preview(open) => {
            let owner = cx.weak_entity();
            preview_body(
                &view.panel_ui,
                open,
                locale,
                move |action, window, cx| {
                    let _ = owner.update(cx, |view, cx| view.dispatch(action, window, cx));
                },
                cx,
            )
        }
        Panel::Files { .. } => files_body(&view.panel_ui.files, locale),
        Panel::Agents { .. } => agents_body(view, cx),
    });
    Some(body.into_any_element())
}

fn opener_name(opener: Opener, locale: Locale) -> &'static str {
    match opener {
        Opener::Editor(editor) => editor.name(),
        Opener::DefaultApp => locale.text("Default App", "默认应用"),
        Opener::Terminal => locale.text("Terminal", "终端"),
        Opener::Reveal => preview::reveal_label(locale),
    }
}

fn opener_label(opener: Opener, name: &'static str, image: Option<Arc<RenderImage>>) -> Div {
    let icon = match image {
        Some(image) => img(image).size(px(16.)).flex_none().into_any_element(),
        None => Icon::new(match opener {
            Opener::Editor(_) => IconName::FileText,
            Opener::DefaultApp => IconName::ExternalLink,
            Opener::Terminal => IconName::SquareTerminal,
            Opener::Reveal => IconName::FolderOpen,
        })
        .size(px(16.))
        .flex_none()
        .into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(icon)
        .child(Text::new(opener.key().into(), name.into()))
}

fn open_controls(
    view: &Conversation,
    preview: &Preview,
    cx: &Context<Conversation>,
) -> Vec<AnyElement> {
    if matches!(
        preview.content,
        PreviewContent::Missing | PreviewContent::Failed(_)
    ) {
        return Vec::new();
    }
    let Some(apps) = &view.state.apps else {
        return Vec::new();
    };
    let locale = view.state.locale();
    let offered = preview::offered(preview, apps);
    let chosen = preview::primary(&offered, view.state.opener());
    let path = preview.path.clone();
    let line = preview.lines.map(|line| line.start);
    let app_icon = |opener| {
        view.panel_ui
            .app_icons
            .iter()
            .find(|(candidate, _)| *candidate == opener)
            .map(|(_, image)| image.clone())
    };
    let name = opener_name(chosen, locale);
    let open = command(
        "preview-open",
        Action::OpenFileWith {
            opener: chosen,
            path: path.clone(),
            line,
        },
        cx,
    )
    .accessibility_label(name)
    .child(opener_label(chosen, name, app_icon(chosen)));
    let choices: Vec<_> = offered
        .iter()
        .map(|app| app.opener)
        .chain([Opener::Reveal])
        .map(|opener| (opener, app_icon(opener)))
        .collect();
    let entity = cx.weak_entity();
    let menu = Button::new("preview-open-menu")
        .small()
        .ghost()
        .icon(IconName::ChevronDown)
        .accessibility_label(locale.text("Open with", "打开方式"))
        .dropdown_menu(move |menu, _, _| {
            choices.iter().fold(menu, |menu, (opener, image)| {
                let entity = entity.clone();
                let opener = *opener;
                let name = opener_name(opener, locale);
                let image = image.clone();
                let action = Action::OpenFileWith {
                    opener,
                    path: path.clone(),
                    line,
                };
                menu.item(
                    PopupMenuItem::element(move |_, _| opener_label(opener, name, image.clone()))
                        .on_click(move |_, window, cx| {
                            let _ = entity
                                .update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
                        }),
                )
            })
        });
    vec![open.into_any_element(), menu.into_any_element()]
}

fn notice(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px_3()
        .py_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn open_preview_dialog(
    open: crate::state::PreviewPanel,
    title: String,
    locale: Locale,
    owner: WeakEntity<Conversation>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut ui = PanelUi::default();
    ui.load_preview(&open, cx);
    let preview = Rc::new((open, ui));
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        let preview = preview.clone();
        let owner = owner.clone();
        dialog
            .title(div().text_sm().min_h_5().truncate().child(title.clone()))
            .width((size.width - px(48.)).clamp(px(1.), px(1200.)))
            .h(size.height)
            .pt_2()
            .pb_0()
            .overflow_hidden()
            .overlay_closable(true)
            .keyboard(true)
            .content(move |content, _, cx| {
                let (open, ui) = preview.as_ref();
                let owner = owner.clone();
                content.p_0().min_h_0().child(
                    div()
                        .id("file-preview-dialog")
                        .test_support()
                        .flex()
                        .flex_col()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .child(preview_body(
                            ui,
                            open,
                            locale,
                            move |action, window, cx| {
                                if matches!(action, Action::PreviewFile { .. }) {
                                    window.close_dialog(cx);
                                }
                                let _ =
                                    owner.update(cx, |view, cx| view.dispatch(action, window, cx));
                            },
                            cx,
                        )),
                )
            })
    });
}

fn preview_body(
    ui: &PanelUi,
    open: &crate::state::PreviewPanel,
    locale: Locale,
    dispatch: impl Fn(Action, &mut Window, &mut App) + Send + Sync + 'static,
    cx: &App,
) -> AnyElement {
    let Some(preview) = &open.preview else {
        return notice(locale.text("Reading…", "读取中…"), cx).into_any_element();
    };
    let mut content = div().flex().flex_col().flex_1().min_h_0().min_w_0();
    match &preview.content {
        PreviewContent::Markdown { text, .. } if !open.source => {
            let base = host_parent(&preview.path);
            let text = TextView::markdown(("file-preview-markdown", open.request), text.clone())
                .text_size(super::content_font_size(cx))
                .inline_code_style(StyleRefinement::default().text_size(cx.theme().mono_font_size))
                .style(
                    gpui_kit::component::text::TextViewStyle::default()
                        .code_block(super::code_theme::block(cx)),
                )
                .image_source(|_| ImageSource::Custom(Arc::new(|_, _| None)))
                .on_link_click(move |url, _, window, cx| {
                    let action = preview_link(url, &base);
                    if let Some(action) = action {
                        dispatch(action, window, cx);
                    }
                });
            content
                .child(
                    div()
                        .id(("preview-markdown-scroll", open.request))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p_3()
                        .child(text),
                )
                .into_any_element()
        }
        PreviewContent::Markdown { .. } | PreviewContent::Text { .. } => {
            let (truncated, large) = match &preview.content {
                PreviewContent::Text {
                    truncated,
                    large_markdown,
                    ..
                } => (*truncated, *large_markdown),
                _ => (false, false),
            };
            if truncated {
                content = content.child(notice(
                    locale.text(
                        "Larger than 1 MiB; showing the first 1 MiB",
                        "文件超过 1 MiB，只显示前 1 MiB",
                    ),
                    cx,
                ));
            }
            if large {
                content = content.child(notice(
                    locale.text("Large file, shown as source", "文件较大，以源码显示"),
                    cx,
                ));
            }
            if let Some(text) =
                preview::line_notice(preview.lines, open.line_starts.len(), truncated, locale)
            {
                content = content.child(notice(text, cx));
            }
            content
                .child(code_body(ui, preview.clone(), open.request, cx))
                .into_any_element()
        }
        PreviewContent::Image(None) => {
            notice(locale.text("Reading…", "读取中…"), cx).into_any_element()
        }
        PreviewContent::Image(Some(image)) => {
            if let (Some(gpui_image), Some(data)) = (&ui.image, &image.data) {
                let native = super::transcript::image_size(data);
                content = content.child(
                    div()
                        .id("preview-image-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p_3()
                        .child(
                            super::transcript::image_thumbnail(
                                gpui_image.clone(),
                                native,
                                native.width,
                            )
                            .id("open-preview-image")
                            .mx_auto()
                            .cursor_pointer()
                            .on_click({
                                let image = gpui_image.clone();
                                move |_, window, cx| {
                                    super::transcript::open_image(
                                        image.clone(),
                                        native,
                                        locale,
                                        window,
                                        cx,
                                    );
                                }
                            }),
                        ),
                );
            } else {
                content = content.child(notice(
                    locale.text("Image preview unavailable", "图片预览不可用"),
                    cx,
                ));
            }
            content.into_any_element()
        }
        PreviewContent::Directory => {
            notice(locale.text("This is a folder", "这是一个文件夹"), cx).into_any_element()
        }
        PreviewContent::Binary => notice(
            locale.text("Binary file, not previewed", "二进制文件，无法预览"),
            cx,
        )
        .into_any_element(),
        PreviewContent::Missing => notice(
            format!(
                "{}\n{}",
                locale.text("File not found", "找不到文件"),
                preview.path
            ),
            cx,
        )
        .into_any_element(),
        PreviewContent::Failed(error) => notice(
            format!(
                "{}: {error}\n{}",
                locale.text("Cannot read", "无法读取"),
                preview.path
            ),
            cx,
        )
        .into_any_element(),
    }
}

fn host_parent(path: &str) -> String {
    path.rsplit_once(['/', '\\'])
        .map_or_else(String::new, |(parent, _)| {
            if parent.is_empty() && path.starts_with('/') {
                "/".into()
            } else if parent.len() == 2 && parent.ends_with(':') {
                format!("{parent}{}", &path[2..3])
            } else {
                parent.into()
            }
        })
}

fn short_line(text: &str) -> &str {
    text.char_indices()
        .nth(2_000)
        .map_or(text, |(end, _)| &text[..end])
}

fn preview_link(url: &str, base: &str) -> Option<Action> {
    use meerkat_presentation::links::{Target, classify};
    match classify(url) {
        Target::File(_) => Some(Action::PreviewFile {
            target: url.into(),
            base: Some(base.into()),
        }),
        Target::Web | Target::Mail => Some(Action::OpenUrl(url.into())),
        _ => None,
    }
}

/// Intersect stored syntax spans with just the laid-out (possibly shortened) line.
pub(super) fn line_spans(
    tokens: &[(Range<usize>, Token)],
    start: usize,
    len: usize,
) -> Vec<(Range<usize>, Option<Token>)> {
    let end = start + len;
    let mut spans = Vec::new();
    let mut cursor = start;
    let first = tokens.partition_point(|(range, _)| range.end <= start);
    for (range, token) in tokens[first..]
        .iter()
        .take_while(|(range, _)| range.start < end)
    {
        let lo = range.start.max(start);
        let hi = range.end.min(end);
        if cursor < lo {
            spans.push((cursor - start..lo - start, None));
        }
        if lo < hi {
            spans.push((lo - start..hi - start, Some(*token)));
        }
        cursor = hi;
    }
    if cursor < end {
        spans.push((cursor - start..end - start, None));
    }
    spans
}

pub(super) fn token_color(token: Option<Token>, cx: &App) -> Hsla {
    let syntax = &cx.theme().highlight_theme.style.syntax;
    let style = match token {
        Some(Token::Keyword) => syntax.keyword,
        Some(Token::String) => syntax.string,
        Some(Token::Comment) => syntax.comment,
        Some(Token::Number) => syntax.number,
        Some(Token::Function) => syntax.function,
        Some(Token::Type) => syntax.type_,
        Some(Token::Added) => return super::color(super::palette(cx).code_added),
        Some(Token::Removed) => return super::color(super::palette(cx).code_removed),
        None => None,
    };
    style
        .and_then(|style| style.color)
        .unwrap_or_else(|| super::code_theme::foreground(cx))
}

fn code_body(ui: &PanelUi, preview: Arc<Preview>, request: u64, cx: &App) -> AnyElement {
    let starts = ui.starts.clone();
    let selection = ui.selection.clone();
    let scroll = ui.code_scroll.clone();
    let count = starts.len();
    let digits = count.max(1).ilog10() + 1;
    let gutter_width = (cx.theme().mono_font_size * (digits as f32 * 0.67) + px(24.)).max(px(58.));
    let body = uniform_list(("preview-code", request), count, move |range, _, cx| {
        let text = preview_text(&preview).unwrap_or("");
        let tokens = match &preview.content {
            PreviewContent::Text { tokens, .. } => tokens.as_slice(),
            _ => &[],
        };
        range
            .map(|index| {
                let text = preview::line_text(text, &starts, index);
                let spans = line_spans(tokens, starts[index], text.len());
                let selected = preview
                    .lines
                    .is_some_and(|lines| index + 1 >= lines.start && index < lines.end);
                div()
                    .id(("preview-line", index))
                    .flex()
                    .h(cx.theme().mono_font_size + px(8.))
                    .min_w_full()
                    .pr_3()
                    .font_family(monospace_font())
                    .text_size(cx.theme().mono_font_size)
                    .whitespace_nowrap()
                    .when(selected, |row| row.bg(cx.theme().sidebar_accent))
                    .child(
                        div()
                            .w(gutter_width)
                            .flex_none()
                            .pr_3()
                            .text_right()
                            .text_color(cx.theme().muted_foreground)
                            .child((index + 1).to_string()),
                    )
                    .children(spans.into_iter().map(|(range, token)| {
                        let id: ElementId = SharedString::from(format!(
                            "preview-code/{request}/{index}/{}",
                            range.start
                        ))
                        .into();
                        let shown = text[range.clone()].to_owned();
                        let label = match &selection {
                            Some(handle) => SelectableText::with_handle(id, handle.clone(), shown),
                            None => SelectableText::new(id, shown),
                        };
                        label
                            .document_order((starts[index] + range.start) as u64)
                            .text_style(TextStyleRefinement {
                                color: Some(token_color(token, cx)),
                                ..Default::default()
                            })
                    }))
                    .into_any_element()
            })
            .collect()
    })
    .track_scroll(&scroll)
    .with_width_from_item(ui.widest_line)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .flex_1()
    .min_h_0();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(super::code_theme::background(cx))
        .child(body)
        .child(Scrollbar::new(&scroll))
        .into_any_element()
}

fn diff_counts(file: &FileChange, cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .gap_2()
        .text_xs()
        .child(
            div()
                .text_color(token_color(Some(Token::Added), cx))
                .child(format!("+{}", file.added)),
        )
        .child(
            div()
                .text_color(token_color(Some(Token::Removed), cx))
                .child(format!("−{}", file.removed)),
        )
}

fn open_diff_dialog(
    document: Rc<FileDiffDocument>,
    locale: Locale,
    window: &mut Window,
    cx: &mut App,
) {
    let ui = Rc::new(FileDiffUi {
        document,
        ..Default::default()
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let size = window.viewport_size();
        dialog
            .title(locale.text("File changes", "文件变更"))
            .width((size.width - px(48.)).clamp(px(1.), px(1200.)))
            .overlay_closable(true)
            .keyboard(true)
            .content({
                let ui = ui.clone();
                move |content, _, _| {
                    content.min_h_0().child(
                        div()
                            .id("file-diff-dialog")
                            .test_support()
                            .flex()
                            .flex_col()
                            .w_full()
                            .h((size.height - px(160.)).max(px(1.)))
                            .child(files_body(&ui, locale)),
                    )
                }
            })
    });
}

fn files_body(ui: &FileDiffUi, locale: Locale) -> AnyElement {
    let document = ui.document.clone();
    let scroll = ui.scroll.clone();
    let list = uniform_list(
        "file-diff-lines",
        document.rows.len(),
        move |range, _, cx| {
            range
                .map(|index| {
                    let palette = super::palette(cx);
                    let item = &document.rows[index];
                    let row = div()
                        .id(match item {
                            FileDiffRow::Heading(file_index) => ("diff-file", *file_index),
                            _ => ("diff-line", index),
                        })
                        .test_support()
                        .flex()
                        .items_center()
                        .h(cx.theme().mono_font_size + px(12.))
                        .min_w_full()
                        .px_3()
                        .font_family(monospace_font())
                        .text_size(cx.theme().mono_font_size)
                        .whitespace_nowrap();
                    match item {
                        FileDiffRow::Heading(file_index) => {
                            let file = &document.files[*file_index];
                            let (badge_label, badge_fg, badge_bg) = match file.change {
                                FileChangeKind::Create => {
                                    let c = super::color(palette.code_added);
                                    (locale.text("Added", "新增"), c, c.opacity(0.16))
                                }
                                FileChangeKind::Delete => {
                                    let c = super::color(palette.code_removed);
                                    (locale.text("Deleted", "删除"), c, c.opacity(0.16))
                                }
                                FileChangeKind::Edit | FileChangeKind::Unknown(_) => {
                                    let c = cx.theme().primary;
                                    (locale.text("Edited", "修改"), c, c.opacity(0.14))
                                }
                            };
                            row.gap_2()
                                .bg(super::color(palette.code_header))
                                .border_t_1()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    div()
                                        .flex_none()
                                        .px_1p5()
                                        .rounded(px(4.))
                                        .bg(badge_bg)
                                        .text_color(badge_fg)
                                        .font_weight(FontWeight::NORMAL)
                                        .child(badge_label),
                                )
                                .child(progress::shown_path(&file.path, &document.cwd))
                                .child(diff_counts(file, cx))
                        }
                        FileDiffRow::Rename(file_index) => {
                            let file = &document.files[*file_index];
                            let from = file.from.as_deref().unwrap_or_default();
                            row.text_color(cx.theme().muted_foreground).child(format!(
                                "{} → {}",
                                progress::shown_path(from, &document.cwd),
                                progress::shown_path(&file.path, &document.cwd),
                            ))
                        }
                        FileDiffRow::Truncated => row
                            .text_color(cx.theme().muted_foreground)
                            .child(locale.text("Diff preview is truncated.", "Diff 预览已截断。")),
                        FileDiffRow::Unavailable(file_index) => {
                            let file = &document.files[*file_index];
                            let label = if file.change == FileChangeKind::Delete {
                                match locale {
                                    Locale::Chinese => {
                                        format!("已删除整个文件（{} 行）", file.removed)
                                    }
                                    Locale::English => {
                                        format!("Deleted the whole file ({} lines)", file.removed)
                                    }
                                }
                            } else {
                                locale
                                    .text("No text diff available", "没有可显示的文本差异")
                                    .to_owned()
                            };
                            row.text_color(cx.theme().muted_foreground).child(label)
                        }
                        FileDiffRow::Hunk(DiffRow::Separator { from, to }) => {
                            let label = match locale {
                                Locale::Chinese => format!("第 {from}–{to} 行"),
                                Locale::English => format!("Lines {from}–{to}"),
                            };
                            row.bg(cx.theme().muted)
                                .text_color(cx.theme().muted_foreground)
                                .child(label)
                        }
                        FileDiffRow::Hunk(DiffRow::Line { number, mark, text }) => {
                            let (tint, marker) = match mark {
                                '+' => (Some(palette.diff_added_bg), palette.code_added),
                                '-' => (Some(palette.diff_removed_bg), palette.code_removed),
                                _ => (None, palette.muted),
                            };
                            row.when_some(tint, |row, tint| row.bg(super::color(tint)))
                                .child(
                                    div()
                                        .w_11()
                                        .flex_none()
                                        .text_right()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(number.to_string()),
                                )
                                .child(
                                    div()
                                        .w_6()
                                        .flex_none()
                                        .text_center()
                                        .text_color(super::color(marker))
                                        .child(mark.to_string()),
                                )
                                .child(SelectableText::new(
                                    ("diff-text", index),
                                    short_line(text).to_owned(),
                                ))
                        }
                    }
                    .into_any_element()
                })
                .collect()
        },
    )
    .with_width_from_item(ui.document.widest_row)
    .track_scroll(&scroll)
    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
    .flex_1()
    .min_h_0();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(list)
        .child(Scrollbar::new(&scroll))
        .into_any_element()
}

fn agents_body(view: &Conversation, cx: &Context<Conversation>) -> AnyElement {
    let locale = view.state.locale();
    let agents = view.panel_ui.agents.clone();
    if agents.is_empty() {
        return notice(locale.text("No background agents", "没有后台 Agent"), cx)
            .into_any_element();
    }
    let expanded = view.panel_ui.summaries.clone();
    let rows = view.panel_ui.agent_rows.clone();
    let collapsed = view.panel_ui.collapsed_agents.clone();
    let entity = cx.weak_entity();
    let scroll = view.panel_ui.agent_scroll.clone();
    let observed = scroll.clone();
    let clock = view.panel_ui.clock.clone();
    let list = list(scroll.clone(), move |index, _, cx| {
        let source_index = rows[index];
        let agent = &agents[source_index];
        let state = progress::agent_state(agent);
        let group = agent_group(agent);
        let first = source_index == 0 || agent_group(&agents[source_index - 1]) != group;
        let title = agent
            .title
            .as_ref()
            .or(agent.agent_type.as_ref())
            .filter(|text| !text.is_empty())
            .cloned()
            .unwrap_or_else(|| locale.text("Background agent", "后台 Agent").into());
        let mut meta = vec![progress::agent_words(state, locale).to_owned()];
        if let Some(kind) = agent.agent_type.as_ref().filter(|_| agent.title.is_some()) {
            meta.push(kind.clone());
        }
        let duration = if group == 0 {
            progress::started(agent)
                .and_then(|start| std::time::SystemTime::now().duration_since(start).ok())
        } else {
            agent.duration_ms.map(std::time::Duration::from_millis)
        };
        if let Some(duration) = duration {
            meta.push(progress::clock(duration));
        }
        if let Some(tokens) = agent.total_tokens {
            meta.push(format!("{} tokens", progress::grouped(tokens)));
        }
        if let Some(count) = agent.tool_count {
            meta.push(format!(
                "{count} {}",
                locale.text("tool calls", "次工具调用")
            ));
        }
        let id = agent.tool_use_id.clone();
        let open = expanded.borrow().contains(&id);
        let toggle = expanded.clone();
        let observed = observed.clone();
        let (status_icon, status_color) = match state {
            progress::AgentState::Running => (IconName::LoaderCircle, cx.theme().primary),
            progress::AgentState::Finished(meerkat_protocol::view::SubagentState::Failed) => {
                (IconName::CircleX, cx.theme().danger)
            }
            progress::AgentState::Finished(meerkat_protocol::view::SubagentState::Stopped) => {
                (IconName::Square, cx.theme().muted_foreground)
            }
            progress::AgentState::Finished(_) => (IconName::Check, cx.theme().success),
            progress::AgentState::Unknown => (IconName::Info, cx.theme().muted_foreground),
        };
        let mut card = div()
            .id(SharedString::from(format!("agent-card/{id}")))
            .p_3()
            .flex()
            .flex_col()
            .gap_1p5()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(px(8.))
            .relative()
            .bg(cx.theme().background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Icon::new(status_icon)
                            .size(px(14.))
                            .flex_none()
                            .text_color(status_color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(meta.join(" · ")),
            );
        if group == 0 && duration.is_some() {
            let clock = clock.clone();
            card = card.child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        if window.is_visible() && bounds.intersects(&window.content_mask().bounds) {
                            clock.schedule(std::time::Duration::from_secs(1), window, cx);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if let Some(summary) = agent.summary.as_ref().filter(|s| !s.is_empty()) {
            card = card.child(
                Button::new("agent-summary")
                    .xsmall()
                    .ghost()
                    .label(locale.text("Summary", "结果摘要"))
                    .icon(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .on_click(move |_, window, _| {
                        if !toggle.borrow_mut().remove(&id) {
                            toggle.borrow_mut().insert(id.clone());
                        }
                        observed.remeasure_items(index..index + 1);
                        window.refresh();
                    }),
            );
            if open {
                card = card.child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .text_xs()
                        .line_height(relative(1.5))
                        .child(SelectableText::new("agent-summary-text", summary.clone())),
                );
            }
        }
        div()
            .px_3()
            .pt_2()
            .pb_1()
            .flex()
            .flex_col()
            .gap_1p5()
            .when(first, |row| {
                let count = agents
                    .iter()
                    .filter(|agent| agent_group(agent) == group)
                    .count();
                let label = match group {
                    0 => locale.text("Running", "运行中"),
                    1 => locale.text("Finished", "已结束"),
                    _ => locale.text("Unknown", "状态未知"),
                };
                let entity = entity.clone();
                row.child(
                    Button::new(("agent-group", group as usize))
                        .small()
                        .ghost()
                        .label(format!("{label} {count}"))
                        .icon(if collapsed.contains(&group) {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .on_click(move |_, _, cx| {
                            let _ = entity.update(cx, |view, cx| {
                                view.panel_ui.toggle_agent_group(group);
                                cx.notify();
                            });
                        }),
                )
            })
            .when(!collapsed.contains(&group), |row| row.child(card))
            .into_any_element()
    })
    .flex_1()
    .min_h_0();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(list)
        .child(Scrollbar::vertical(&scroll))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{
        PanelUi, host_parent, line_spans, linked_row, ordered_agents, preview_link, short_line,
        visible_agents,
    };
    use crate::tray::Action;
    use gpui_kit::{ListOffset, px};
    use meerkat_presentation::{highlight::Token, links::Lines};
    use meerkat_protocol::view::{SubagentDetails, SubagentState};
    use std::{collections::HashSet, rc::Rc};

    #[gpui_kit::test]
    fn file_preview_dialog_opens_and_closes_in_the_parent_window(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{Locale, Preview, PreviewContent, open_preview_dialog};
        use crate::state::{PreviewPanel, fixtures};
        use gpui_kit::{test::TestWindowExt, *};
        use std::sync::Arc;

        let open = PreviewPanel {
            request: 7,
            host_id: fixtures::host(),
            session: fixtures::address("s"),
            ticket: None,
            image_ticket: None,
            target: "main.rs".into(),
            base: String::new(),
            preview: Some(Arc::new(Preview {
                path: "/project/main.rs".into(),
                lines: None,
                content: PreviewContent::Text {
                    text: "fn main() {}".into(),
                    tokens: vec![],
                    truncated: false,
                    large_markdown: false,
                },
            })),
            line_starts: vec![0],
            source: false,
            back: vec![],
        };
        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
        });
        let parent = crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| Empty)).0;
        cx.update_window(parent, |_, window, cx| {
            open_preview_dialog(
                open,
                "main.rs".into(),
                Locale::English,
                WeakEntity::new_invalid(),
                window,
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(parent, |_, window, cx| {
            window.render_frame(cx);
            let surface = window.find("surface").bounds();
            let code = window.find("file-preview-dialog").bounds();
            let close = window.find("close").bounds();
            assert!(close.top() >= surface.top() && close.bottom() <= code.top());
            assert!(code.top() - surface.top() <= px(38.));
            assert!((code.left() - surface.left()).abs() <= px(1.));
            assert!((surface.right() - code.right()).abs() <= px(1.));
            assert!((surface.bottom() - code.bottom()).abs() <= px(1.));
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(parent, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("file-preview-dialog").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn source_preview_scrolls_horizontally_past_a_short_first_line(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{Preview, PreviewContent, code_body, preview};
        use gpui_kit::{base::TestSupportExt, test::TestWindowExt, *};
        use std::sync::Arc;

        struct SourcePane(PanelUi, Arc<Preview>);

        impl Render for SourcePane {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                div()
                    .id("source-pane")
                    .test_support()
                    .flex()
                    .flex_col()
                    .w(px(240.))
                    .h(px(140.))
                    .child(code_body(&self.0, self.1.clone(), 1, cx))
            }
        }

        let text = format!("fn main() {{\n{}\n}}", "x".repeat(160));
        let starts = Rc::new(
            std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect::<Vec<_>>(),
        );
        let ui = PanelUi {
            widest_line: preview::widest_line(&text, &starts),
            starts,
            ..Default::default()
        };
        let scroll = ui.code_scroll.clone();
        let preview = Arc::new(Preview {
            path: "main.rs".into(),
            lines: None,
            content: PreviewContent::Text {
                text,
                tokens: vec![],
                truncated: false,
                large_markdown: false,
            },
        });
        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
        });
        let (window, _) =
            crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| SourcePane(ui, preview)));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.scroll(
                "source-pane",
                ScrollDelta::Pixels(point(px(-120.), px(0.))),
                cx,
            );
            assert!(scroll.0.borrow().base_handle.offset().x < px(0.));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn diff_dialog_can_render_alongside_the_panel_and_close_with_escape(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use super::{FileDiffUi, files_body, open_diff_dialog};
        use gpui_kit::{test::TestWindowExt, *};
        use meerkat_presentation::language::Locale;
        use meerkat_protocol::view::{DiffHunk, FileChange, FileChangeKind};

        struct DiffPane(FileDiffUi);

        impl Render for DiffPane {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .id("test-diff-panel")
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(files_body(&self.0, Locale::English))
            }
        }

        let change = FileChange {
            path: "src/main.rs".into(),
            from: None,
            change: FileChangeKind::Edit,
            added: 1,
            removed: 1,
            hunks: vec![DiffHunk {
                old_start: 1,
                new_start: 1,
                lines: vec!["-old".into(), "+new".into()],
            }],
            truncated: false,
        };
        let mut second = change.clone();
        second.path = "src/lib.rs".into();
        let mut ui = FileDiffUi::default();
        ui.sync(&[change, second], "");
        let document = ui.document.clone();
        cx.update(|cx| {
            crate::gpui_dev::init_test_theme(cx);
            cx.set_reduce_motion(true);
        });
        let (handle, _) = crate::gpui_test::open_window(cx, None, |_, cx| cx.new(|_| DiffPane(ui)));
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let first = window.find(("diff-file", 0usize)).bounds();
            let line = window.find(("diff-line", 2usize)).bounds();
            let second = window.find(("diff-file", 1usize)).bounds();
            assert!(first.bottom() <= line.top());
            assert!(line.bottom() <= second.top());
        })
        .unwrap();
        cx.update_window(handle, |_, window, cx| {
            open_diff_dialog(document, Locale::English, window, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("file-diff-dialog").bounds().size.width > px(300.));
            let dialog = window.within("file-diff-dialog");
            let first = dialog.find(("diff-file", 0usize)).bounds();
            let second = dialog.find(("diff-file", 1usize)).bounds();
            assert!(first.bottom() < second.top());
            window.press("escape", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("file-diff-dialog").is_none());
        })
        .unwrap();
    }

    #[test]
    fn linked_lines_keep_context_and_never_scroll_outside_file() {
        assert_eq!(linked_row(Some(Lines { start: 10, end: 12 }), 100), 6);
        assert_eq!(
            linked_row(
                Some(Lines {
                    start: 400,
                    end: 410
                }),
                5
            ),
            4
        );
        assert_eq!(linked_row(Some(Lines { start: 1, end: 1 }), 0), 0);
    }

    #[test]
    fn preview_links_keep_host_paths_and_never_request_local_opens() {
        assert_eq!(host_parent("/a/b.md"), "/a");
        assert_eq!(host_parent("/a.md"), "/");
        assert_eq!(host_parent(r"C:\docs\a.md"), r"C:\docs");
        assert_eq!(host_parent(r"C:\a.md"), r"C:\");
        assert!(
            matches!(preview_link("../b.rs:20", r"C:\docs"), Some(Action::PreviewFile { target, base: Some(base) }) if target == "../b.rs:20" && base == r"C:\docs")
        );
        assert!(matches!(
            preview_link("https://example.com", "/a"),
            Some(Action::OpenUrl(_))
        ));
        assert!(preview_link("javascript:alert(1)", "/a").is_none());
    }

    #[test]
    fn syntax_spans_clip_to_visible_line_and_keep_uncolored_gaps() {
        let tokens = vec![
            (0..5, Token::Comment),
            (9..15, Token::String),
            (20..25, Token::Keyword),
        ];
        assert_eq!(
            line_spans(&tokens, 3, 9),
            vec![
                (0..2, Some(Token::Comment)),
                (2..6, None),
                (6..9, Some(Token::String))
            ]
        );
        assert_eq!(line_spans(&tokens, 30, 4), vec![(0..4, None)]);
        assert!(line_spans(&tokens, 0, 0).is_empty());
    }

    fn agent(id: &str, status: SubagentState) -> SubagentDetails {
        SubagentDetails {
            tool_use_id: id.into(),
            agent_id: None,
            title: None,
            agent_type: None,
            background: Some(true),
            status,
            started_at_ms: None,
            duration_ms: None,
            total_tokens: None,
            tool_count: None,
            summary: None,
        }
    }

    #[test]
    fn agent_groups_keep_newest_first_and_collapsed_headers_reachable() {
        let agents = ordered_agents(vec![
            agent("done-old", SubagentState::Completed),
            agent("run-old", SubagentState::Running),
            agent("done-new", SubagentState::Failed),
            agent("run-new", SubagentState::Running),
            agent("unknown", SubagentState::Unknown(99)),
        ]);
        assert_eq!(
            agents
                .iter()
                .map(|a| a.tool_use_id.as_str())
                .collect::<Vec<_>>(),
            vec!["run-new", "run-old", "done-new", "done-old", "unknown"]
        );
        assert_eq!(
            visible_agents(&agents, &HashSet::new()),
            vec![0, 1, 2, 3, 4]
        );
        assert_eq!(
            visible_agents(&agents, &HashSet::from([0, 1])),
            vec![0, 2, 4]
        );
    }

    #[test]
    fn minified_diff_lines_bound_layout_without_splitting_unicode() {
        let line = "中".repeat(20_000);
        assert_eq!(short_line(&line).chars().count(), 2_000);
        assert_eq!(short_line("a\tb"), "a\tb");
    }

    #[test]
    fn agent_updates_keep_reading_card_and_pixel_offset_through_regrouping() {
        let mut panel = PanelUi::default();
        let original = ordered_agents(
            (0..50)
                .map(|index| agent(&format!("agent-{index}"), SubagentState::Running))
                .collect(),
        );
        panel.rebuild_agent_rows(Rc::new(original.clone()), None);
        panel.agent_scroll.scroll_to(ListOffset {
            item_ix: 30,
            offset_in_item: px(17.),
        });
        let wanted = panel.agents[panel.agent_rows[30]].tool_use_id.clone();
        let mut changed = original;
        changed[0].total_tokens = Some(100);
        panel.rebuild_agent_rows(Rc::new(changed.clone()), None);
        let offset = panel.agent_scroll.logical_scroll_top();
        assert_eq!(
            panel.agents[panel.agent_rows[offset.item_ix]].tool_use_id,
            wanted
        );
        assert_eq!(offset.offset_in_item, px(17.));
        // The same card moves into Finished, while others remain running.
        changed
            .iter_mut()
            .find(|agent| agent.tool_use_id == wanted)
            .unwrap()
            .status = SubagentState::Completed;
        panel.rebuild_agent_rows(Rc::new(ordered_agents(changed)), None);
        let offset = panel.agent_scroll.logical_scroll_top();
        assert_eq!(
            panel.agents[panel.agent_rows[offset.item_ix]].tool_use_id,
            wanted
        );
        assert_eq!(offset.offset_in_item, px(17.));
        panel.rebuild_agent_rows(Rc::default(), None);
        assert_eq!(panel.agent_scroll.item_count(), 0);
    }
}
