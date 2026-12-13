mod message;

use gpui_kit::base::{
    TestSupportExt as _,
    motion::{Transition, transition},
};

use gpui_kit::component::{
    ActiveTheme, IconName, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    dialog::DialogEntrance,
    scroll::{Scrollbar, ScrollbarHandle},
};
use gpui_kit::{prelude::FluentBuilder, *};
use meerkat_presentation::images::ImageData;
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{ActivityStep, ActivityView, MessageBody, MessageRole, MessageView};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

pub(super) fn image_size(data: &ImageData) -> Size<Pixels> {
    size(px(data.width.max(1) as f32), px(data.height.max(1) as f32))
}

/// Reserve the image's aspect ratio in layout before the image has decoded.
pub(super) fn image_thumbnail(
    image: Arc<gpui_kit::Image>,
    native: Size<Pixels>,
    width_limit: Pixels,
) -> Div {
    div()
        .w(native.width.min(width_limit))
        .max_w_full()
        .aspect_ratio(native.width / native.height)
        .flex_none()
        .relative()
        .overflow_hidden()
        .child(
            img(image)
                .id("thumbnail-image")
                .absolute()
                .inset_0()
                .size_full(),
        )
}

/// The window overlay owns focus, Escape, and backdrop dismissal for both image entry points.
pub(super) fn open_image(
    image: Arc<gpui_kit::Image>,
    native: Size<Pixels>,
    locale: Locale,
    window: &mut Window,
    cx: &mut App,
) {
    let original_size = Rc::new(Cell::new(false));
    let scroll = ScrollHandle::default();
    window.open_dialog(cx, move |dialog, window, _| {
        let viewport = window.viewport_size();
        let rem = window.rem_size();
        let view_width = native
            .width
            .max(rem * 2.5)
            .min(rem * 64.)
            .min((viewport.width * 0.85).max(px(1.)));
        let show_original = original_size.get();
        let image_size = if show_original {
            native
        } else {
            let scale = (view_width / native.width).min(1.);
            native.map(|dimension| dimension * scale)
        };
        let view_height = image_size
            .height
            .max(rem * 2.)
            .min((viewport.height * 0.68).max(px(1.)));
        let center_inset = ((view_width - image_size.width) * 0.5).max(px(0.));
        let source = image.clone();
        let mode = original_size.clone();
        let viewport_scroll = scroll.clone();
        let scale_scroll = scroll.clone();
        dialog
            .centered()
            .entrance(DialogEntrance::Fade)
            .width(view_width)
            .bg(transparent_black())
            .border_0()
            .min_h_0()
            .p_0()
            .close_button(false)
            .overlay_closable(true)
            .keyboard(true)
            .content(move |content, _, _| {
                content.min_h_0().child(
                    div()
                        .id("image-viewer")
                        .test_support()
                        .w_full()
                        .h(view_height)
                        .relative()
                        .overflow_hidden()
                        .child(
                            div()
                                .id("image-viewer-scroll")
                                .size_full()
                                .flex()
                                .overflow_scroll()
                                .track_scroll(&viewport_scroll)
                                .child(
                                    img(source.clone())
                                        .id("image-viewer-image")
                                        .w(image_size.width)
                                        .h(image_size.height)
                                        .ml(center_inset)
                                        .flex_none()
                                        .test_support(),
                                ),
                        )
                        .child(Scrollbar::new(&viewport_scroll))
                        .child(
                            div()
                                .absolute()
                                .top_2()
                                .right_3()
                                .group("image-viewer-corner")
                                .child(
                                    Button::new("image-viewer-close")
                                        .small()
                                        .secondary()
                                        .icon(IconName::Close)
                                        .accessibility_label(locale.text("Close image", "关闭图片"))
                                        .tooltip_with_action(
                                            locale.text("Close image", "关闭图片"),
                                            &gpui_kit::base::actions::Cancel,
                                            Some("Dialog"),
                                        )
                                        .opacity(0.)
                                        .group_hover("image-viewer-corner", |style| {
                                            style.opacity(1.)
                                        })
                                        .focus_visible(|style| style.opacity(1.))
                                        .on_click(|_, window, cx| window.close_dialog(cx)),
                                ),
                        ),
                )
            })
            .when(native.width > view_width || show_original, |dialog| {
                dialog.footer(
                    div().flex().justify_end().child(
                        Button::new("image-viewer-scale")
                            .small()
                            .secondary()
                            .label(if show_original {
                                locale.text("Fit width", "适合宽度")
                            } else {
                                locale.text("Actual size", "原始尺寸")
                            })
                            .on_click(move |_, window, _| {
                                mode.set(!show_original);
                                scale_scroll.set_offset(Point::default());
                                window.refresh();
                            }),
                    ),
                )
            })
    });
}

const TOP_PADDING: Rems = rems(1.);
const BOTTOM_PADDING: Rems = rems(0.75);
const CONTINUATION_GAP: Rems = rems(0.);
const PROCESS_GAP: Rems = rems(0.625);
const MESSAGE_GAP: Rems = rems(0.75);
const STEERED_GAP: Rems = rems(1.);
const REPLY_GAP: Rems = rems(1.25);
const USER_TURN_GAP: Rems = rems(1.5);
const OUTLINE_ROOM: f32 = 72.;
const OUTLINE_TICK_WIDTHS: [f32; 5] = [28., 21., 15., 10., 6.];
const READING_COLUMN: f32 = 720.;
const SCROLLBAR_GUTTER: f32 = 12.;
// Provisional heights reserve scroll range without laying out offscreen Markdown.
// GPUI replaces these hints with actual heights as rows enter the viewport.
const MESSAGE_HEIGHT_HINT: f32 = 160.;
const ACTIVITY_HEIGHT_HINT: f32 = 40.;

fn has_actions(row: &Row) -> bool {
    row.role == MessageRole::Assistant
        && !matches!(row.body, MessageBody::Notice(_) | MessageBody::Review(_))
}

fn row_shows_actions(messages: &[Row], turn_groups: &TurnGroups, index: usize) -> bool {
    let intermediate = turn_groups
        .for_row(index)
        .is_some_and(|meta| index < meta.final_ix);
    has_actions(&messages[index]) && !intermediate
}

fn row_top_gap(
    messages: &[Row],
    turn_groups: &TurnGroups,
    index: usize,
    turn_expanded: bool,
    has_activity_before: bool,
) -> Rems {
    let base_gap = |ix: usize| -> Rems {
        let role = messages[ix].role;
        match ix.checked_sub(1) {
            None => TOP_PADDING,
            Some(previous) if role == MessageRole::User => {
                if row_shows_actions(messages, turn_groups, previous) {
                    MESSAGE_GAP
                } else {
                    USER_TURN_GAP
                }
            }
            Some(previous) if messages[previous].role == MessageRole::User => REPLY_GAP,
            Some(previous) if row_shows_actions(messages, turn_groups, previous) => {
                CONTINUATION_GAP
            }
            Some(_) => MESSAGE_GAP,
        }
    };
    let Some(meta) = turn_groups.for_row(index) else {
        return base_gap(index);
    };
    let role = messages[index].role;
    if !turn_expanded {
        if index == meta.final_ix {
            return if meta.has_mid_user {
                REPLY_GAP
            } else {
                base_gap(meta.first_ix)
            };
        }
        if meta.has_mid_user && role == MessageRole::User {
            return STEERED_GAP;
        }
        return base_gap(meta.first_ix);
    }
    if index == meta.first_ix {
        return base_gap(index);
    }
    if role == MessageRole::User {
        return if has_activity_before {
            PROCESS_GAP
        } else {
            MESSAGE_GAP
        };
    }
    if index
        .checked_sub(1)
        .is_some_and(|prev| messages[prev].role == MessageRole::User)
    {
        return REPLY_GAP;
    }
    PROCESS_GAP
}

#[derive(PartialEq)]
struct Row {
    id: u64,
    role: MessageRole,
    text: SharedString,
    markdown: bool,
    images: Vec<String>,
    body: MessageBody,
    annotations: Vec<meerkat_protocol::view::Annotation>,
    fork_id: Option<String>,
    duration_ms: Option<u64>,
}

#[derive(Clone)]
struct Attachment {
    image: Arc<gpui_kit::Image>,
    size: Size<Pixels>,
}

type FindCache = (Rc<Vec<Row>>, String, Vec<(usize, Range<usize>)>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct TurnMeta {
    first_id: u64,
    first_ix: usize,
    final_ix: usize,
    duration_ms: Option<u64>,
    collapsible: bool,
    default_collapsed: bool,
    has_mid_user: bool,
    files: Vec<meerkat_protocol::view::FileChange>,
}

#[derive(Default, PartialEq, Eq)]
struct TurnGroups {
    turns: Vec<TurnMeta>,
    by_row: Vec<Option<usize>>,
}

impl TurnGroups {
    fn for_row(&self, row: usize) -> Option<&TurnMeta> {
        self.by_row
            .get(row)
            .and_then(|ix| ix.and_then(|i| self.turns.get(i)))
    }
}

#[derive(Clone, Copy)]
struct ScrollbarRange {
    viewport: Size<Pixels>,
    maximum: Pixels,
}

/// Keep the thumb length stable while GPUI refines offscreen height hints.
#[derive(Clone)]
pub(super) struct TranscriptList {
    state: ListState,
    displayed_range: Rc<Cell<Option<ScrollbarRange>>>,
}

impl TranscriptList {
    fn new() -> Self {
        Self {
            state: ListState::new(1, ListAlignment::Top, px(120.)),
            displayed_range: Default::default(),
        }
    }

    fn range(&self) -> Pixels {
        let viewport = self.state.viewport_bounds().size;
        let live = self.state.max_offset_for_scrollbar().y;
        if let Some(range) = self.displayed_range.get()
            && range.viewport == viewport
            && live > px(0.)
            && range.maximum > px(0.)
        {
            return range.maximum;
        }
        self.displayed_range.set(Some(ScrollbarRange {
            viewport,
            maximum: live,
        }));
        live
    }

    fn remeasure(&self) {
        self.displayed_range.set(None);
        self.state.remeasure();
    }

    pub(super) fn remeasure_items(&self, range: Range<usize>) {
        self.displayed_range.set(None);
        self.state.remeasure_items(range);
    }
}

impl std::ops::Deref for TranscriptList {
    type Target = ListState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl ScrollbarHandle for TranscriptList {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.state.viewport_bounds()
    }

    fn content_size(&self) -> Size<Pixels> {
        self.viewport_bounds().size + size(px(0.), self.range())
    }

    fn offset(&self) -> Point<Pixels> {
        let live = self.state.max_offset_for_scrollbar().y;
        let fraction = if live > px(0.) {
            (self.state.scroll_px_offset_for_scrollbar().y / live).clamp(-1., 0.)
        } else {
            0.
        };
        point(px(0.), self.range() * fraction)
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let range = self.range();
        if range > px(0.) {
            let fraction = (offset.y / range).clamp(-1., 0.);
            self.state.set_offset_from_scrollbar(point(
                px(0.),
                self.state.max_offset_for_scrollbar().y * fraction,
            ));
        }
    }

    fn start_drag(&self) {
        self.state.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.state.scrollbar_drag_ended();
    }
}

pub(super) struct Transcript {
    messages: Rc<Vec<Row>>,
    attachments: Rc<HashMap<String, Attachment>>,
    activities: Rc<Vec<(u64, Arc<ActivityStep>)>>,
    cwd: SharedString,
    locale: Locale,
    list: TranscriptList,
    composer: Option<FocusHandle>,
    activity_scroll: TranscriptList,
    expanded_activities: super::activity::Expanded,
    turn_toggles: Rc<RefCell<HashMap<u64, bool>>>,
    pending_anchor: Option<(u64, Pixels)>,
    outline_hover: Rc<Cell<Option<u64>>>,
    measured_scroll: Rc<Cell<(bool, bool)>>,
    find_row: Option<usize>,
    find_cache: Option<FindCache>,
    find_current: Option<usize>,
    expanded_messages: Rc<RefCell<HashSet<(u64, usize)>>>,
    turns: Vec<meerkat_protocol::view::TurnUsage>,
    usage: Rc<HashMap<u64, meerkat_protocol::view::TurnUsage>>,
    turn_groups: Rc<TurnGroups>,
    text_cache: message::TextCache,
    image_status: Rc<HashMap<String, (bool, bool)>>,
    search_text: HashMap<u64, String>,
}

impl Transcript {
    pub(super) fn last_id(&self) -> Option<u64> {
        self.messages.last().map(|row| row.id)
    }

    pub(super) fn log_diagnostics(&self) {
        let offset = self.list.logical_scroll_top();
        log::trace!(target: "meerkat::ui_diagnostics",
            "transcript messages={} activities={} inline_composer={} scroll_item={} scroll_offset={:?} following_tail={} pending_anchor={:?}",
            self.messages.len(), self.activities.len(), self.composer.is_some(),
            offset.item_ix, offset.offset_in_item, self.list.is_following_tail(), self.pending_anchor);
    }

    pub(super) fn new() -> Self {
        Self {
            messages: Rc::default(),
            activities: Rc::default(),
            attachments: Rc::default(),
            cwd: SharedString::default(),
            locale: Locale::English,
            composer: None,
            activity_scroll: TranscriptList::new(),
            expanded_activities: Default::default(),
            turn_toggles: Default::default(),
            pending_anchor: None,
            outline_hover: Rc::default(),
            measured_scroll: Rc::default(),
            find_row: None,
            find_cache: None,
            find_current: None,
            expanded_messages: Default::default(),
            turns: Vec::new(),
            usage: Rc::default(),
            turn_groups: Rc::default(),
            text_cache: Default::default(),
            image_status: Rc::default(),
            search_text: HashMap::new(),
            // Measure only the viewport and overdraw, including on the first frame
            // and after a pane is resized; other rows retain provisional heights.
            list: TranscriptList::new(),
        }
    }

    pub(super) fn find(&mut self, query: &str, current: Option<usize>, reveal: bool) -> usize {
        let query = query.to_owned();
        let needle: Vec<_> = query.chars().map(crate::ui_support::find::fold).collect();
        if self
            .find_cache
            .as_ref()
            .is_none_or(|(rows, old, _)| !Rc::ptr_eq(rows, &self.messages) || *old != query)
        {
            let matches = if query.is_empty() {
                Vec::new()
            } else {
                self.messages
                    .iter()
                    .enumerate()
                    .flat_map(|(index, row)| {
                        crate::ui_support::find::matches(
                            self.search_text
                                .entry(row.id)
                                .or_insert_with(|| message::searchable(row)),
                            &needle,
                        )
                        .into_iter()
                        .map(move |range| (index, range))
                    })
                    .collect()
            };
            self.find_cache = Some((self.messages.clone(), query, matches));
        }
        let matches = &self.find_cache.as_ref().unwrap().2;
        let previous_row = self.find_row;
        self.find_current = (!matches.is_empty())
            .then(|| current.unwrap_or(0).min(matches.len().saturating_sub(1)));
        self.find_row = self
            .find_current
            .and_then(|current| matches.get(current))
            .map(|(row, _)| *row);
        if previous_row != self.find_row || reveal {
            for row in previous_row.into_iter().chain(self.find_row) {
                if let Some(meta) = self.turn_groups.for_row(row) {
                    self.list.remeasure_items(meta.first_ix..meta.final_ix + 1);
                } else {
                    self.list.remeasure_items(row..row + 1);
                }
            }
        }
        if reveal && let Some(item_ix) = self.find_row {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
        }
        matches.len()
    }

    pub(super) fn reveal_footer(&self) {
        let (state, item_ix) = if self.messages.is_empty() && !self.activities.is_empty() {
            (&self.activity_scroll, self.activities.len())
        } else {
            (&self.list, self.messages.len())
        };
        state.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
    }

    pub(super) fn reading_anchor(&self) -> Option<(u64, Pixels)> {
        if self.pending_anchor.is_some() {
            return self.pending_anchor;
        }
        if self.list.is_following_tail() {
            return None;
        }
        let offset = self.list.logical_scroll_top();
        self.messages
            .get(offset.item_ix)
            .map(|row| (row.id, offset.offset_in_item))
    }

    pub(super) fn restore_anchor(&mut self, anchor: Option<(u64, Pixels)>) {
        self.pending_anchor = anchor;
    }

    pub(super) fn sync<'a>(
        &mut self,
        messages: impl Iterator<Item = (u64, &'a MessageView)>,
        activities: impl Iterator<Item = &'a ActivityView>,
        image: impl Fn(&str) -> Option<ImageData>,
        locale: Locale,
        cx: &mut Context<Self>,
    ) {
        let changed = self.update_messages(messages, locale);
        let mut activities: Vec<_> = activities
            .flat_map(|activity| {
                activity
                    .steps
                    .iter()
                    .map(|step| (activity.after, Arc::new(step.clone())))
            })
            .collect();
        activities.sort_by_key(|(after, _)| *after);
        let activities_changed = *self.activities != activities;
        if activities_changed {
            if activities.len() > self.activities.len() {
                self.activity_scroll.splice(
                    self.activities.len()..self.activities.len(),
                    activities.len() - self.activities.len(),
                );
            } else if activities.len() < self.activities.len() {
                self.activity_scroll
                    .splice(activities.len()..self.activities.len(), 0);
            }
            self.activity_scroll
                .state
                .clone()
                .with_uniform_item_height(px(ACTIVITY_HEIGHT_HINT));
            self.activity_scroll.remeasure();
            self.activities = Rc::new(activities);
            self.rebuild_turn_metrics();
            self.list.remeasure();
        }
        let mut attachments = HashMap::new();
        let mut images_changed = false;
        for row in self.messages.iter() {
            for id in &row.images {
                if attachments.contains_key(id) {
                    continue;
                }
                let Some(data) = image(id) else { continue };
                let attachment = if let Some(previous) = self.attachments.get(id) {
                    previous.clone()
                } else {
                    images_changed = true;
                    let mut hash = DefaultHasher::new();
                    id.hash(&mut hash);
                    let Some(format) = ImageFormat::from_mime_type(data.media_type) else {
                        continue;
                    };
                    Attachment {
                        image: Arc::new(gpui_kit::Image {
                            format,
                            bytes: data.bytes.to_vec(),
                            id: hash.finish(),
                        }),
                        size: image_size(&data),
                    }
                };
                attachments.insert(id.clone(), attachment);
            }
        }
        if images_changed || attachments.len() != self.attachments.len() {
            self.attachments = Rc::new(attachments);
            self.list.remeasure();
            images_changed = true;
        }
        if changed || activities_changed || images_changed {
            cx.notify();
        }
    }

    pub(super) fn sync_usage<'a>(
        &mut self,
        turns: impl Iterator<Item = &'a meerkat_protocol::view::TurnUsage>,
        cx: &mut Context<Self>,
    ) {
        let turns: Vec<_> = turns.cloned().collect();
        if self.turns == turns {
            return;
        }
        self.turns = turns;
        if self.rebuild_turn_metrics() {
            self.list.remeasure();
            cx.notify();
        }
    }

    fn rebuild_turn_metrics(&mut self) -> bool {
        let mut usage = HashMap::new();
        let mut groups = TurnGroups {
            turns: Vec::new(),
            by_row: vec![None; self.messages.len()],
        };
        let mut add_turn = |span_start: usize,
                            span_end: usize,
                            turn: Option<&meerkat_protocol::view::TurnUsage>,
                            completed: bool| {
            let final_ix = (span_start..span_end).rev().find(|&ix| {
                has_actions(&self.messages[ix])
                    && !message::hidden(&self.messages[ix], &self.messages)
            });
            let Some(final_ix) = final_ix else { return };
            if let Some(turn) = turn {
                usage.insert(self.messages[final_ix].id, turn.clone());
            }
            let first_ix = (span_start..=final_ix)
                .find(|&ix| {
                    self.messages[ix].role != MessageRole::User
                        && !message::hidden(&self.messages[ix], &self.messages)
                })
                .unwrap_or(final_ix);
            let first_id = self.messages[first_ix].id;
            let duration_ms = turn.and_then(|t| t.duration_ms).or_else(|| {
                (first_ix..=final_ix)
                    .rev()
                    .filter(|&ix| has_actions(&self.messages[ix]))
                    .find_map(|ix| self.messages[ix].duration_ms)
            });
            let act_start = first_ix.checked_sub(1).map_or(0, |prev| {
                self.activities
                    .partition_point(|(after, _)| *after <= self.messages[prev].id)
            });
            let act_end = self
                .activities
                .partition_point(|(after, _)| *after <= self.messages[final_ix].id);
            let turn_activities = &self.activities[act_start..act_end];
            let has_turn_activities = turn_activities.iter().any(|(_, step)| {
                !matches!(step.kind, meerkat_protocol::view::ActivityKind::Unknown)
            });
            let files = turn_activities
                .iter()
                .filter_map(|(_, step)| match &step.kind {
                    meerkat_protocol::view::ActivityKind::File(file) => Some(file.clone()),
                    _ => None,
                })
                .collect();
            let has_mid_user =
                (first_ix + 1..final_ix).any(|ix| self.messages[ix].role == MessageRole::User);
            let has_process_messages = (first_ix..final_ix).any(|ix| {
                self.messages[ix].role != MessageRole::User
                    && !message::hidden(&self.messages[ix], &self.messages)
            });
            let has_unanswered_question = (first_ix..final_ix).any(|ix| {
                matches!(self.messages[ix].body, MessageBody::Questions { .. })
                    && !message::hidden(&self.messages[ix], &self.messages)
            });
            let collapsible =
                has_process_messages || (duration_ms.is_some() && has_turn_activities);
            let default_collapsed = collapsible && completed && !has_unanswered_question;
            let turn_ix = groups.turns.len();
            groups.turns.push(TurnMeta {
                first_id,
                first_ix,
                final_ix,
                duration_ms,
                collapsible,
                default_collapsed,
                has_mid_user,
                files,
            });
            for slot in &mut groups.by_row[first_ix..=final_ix] {
                *slot = Some(turn_ix);
            }
        };

        // Pass 1: ended turns backed by Host `TurnUsage` (each produces at most one duration header,
        // even when a steered user message appears mid-turn).
        let mut cursor = 0;
        for turn in &self.turns {
            let end = self
                .messages
                .partition_point(|row| row.id < turn.after)
                .max(cursor);
            add_turn(cursor, end, Some(turn), true);
            cursor = end;
        }

        // Pass 2: trailing messages after the last `TurnUsage` (live turn or fallback `duration_ms`).
        let mut index = cursor;
        while index < self.messages.len() {
            if self.messages[index].role == MessageRole::User {
                index += 1;
                continue;
            }
            let span_end = self.messages[index..]
                .iter()
                .position(|row| row.role == MessageRole::User)
                .map_or(self.messages.len(), |offset| index + offset);
            let has_fallback_duration = (index..span_end)
                .filter(|&ix| has_actions(&self.messages[ix]))
                .any(|ix| self.messages[ix].duration_ms.is_some());
            let completed = has_fallback_duration || span_end < self.messages.len();
            add_turn(index, span_end, None, completed);
            index = span_end;
        }

        let changed = *self.usage != usage || *self.turn_groups != groups;
        if changed {
            self.usage = Rc::new(usage);
            self.turn_groups = Rc::new(groups);
        }
        changed
    }

    pub(super) fn sync_image_status(
        &mut self,
        status: impl Fn(&str) -> (bool, bool),
        cx: &mut Context<Self>,
    ) {
        let statuses = self
            .messages
            .iter()
            .flat_map(|row| row.images.iter())
            .map(|id| (id.clone(), status(id)))
            .collect::<HashMap<_, _>>();
        if *self.image_status != statuses {
            self.image_status = Rc::new(statuses);
            self.list.remeasure();
            cx.notify();
        }
    }

    pub(super) fn set_cwd(&mut self, cwd: &str) {
        if self.cwd.as_ref() != cwd {
            self.cwd = SharedString::from(cwd.to_owned());
        }
    }

    pub(super) fn set_composer(&mut self, focus: Option<FocusHandle>) {
        if self.composer != focus {
            let index = self.messages.len();
            self.list
                .splice_focusable(index..index + 1, [focus.clone()]);
            let activity = self.activities.len();
            self.activity_scroll
                .splice_focusable(activity..activity + 1, [focus.clone()]);
        }
        self.composer = focus;
    }

    pub(super) fn remeasure_text(&self) {
        self.list.remeasure();
        self.activity_scroll.remeasure();
    }

    pub(super) fn remeasure_composer(&self) {
        let index = self.messages.len();
        self.list.remeasure_items(index..index + 1);
        let activity = self.activities.len();
        self.activity_scroll.remeasure_items(activity..activity + 1);
    }

    fn update_messages<'a>(
        &mut self,
        messages: impl Iterator<Item = (u64, &'a MessageView)>,
        locale: Locale,
    ) -> bool {
        let old_start = self.messages.first().map(|row| row.id);
        let messages: Vec<_> = messages
            .map(
                |(
                    id,
                    MessageView {
                        role,
                        text,
                        body,
                        images,
                        annotations,
                        fork_id,
                        duration_ms,
                        ..
                    },
                )| {
                    let previous = old_start
                        .and_then(|start| id.checked_sub(start))
                        .and_then(|index| usize::try_from(index).ok())
                        .and_then(|index| self.messages.get(index))
                        .filter(|row| row.id == id && row.text.as_str() == text);
                    Row {
                        id,
                        role: *role,
                        text: previous.map_or_else(|| text.clone().into(), |row| row.text.clone()),
                        markdown: *role == MessageRole::Assistant
                            && matches!(body, MessageBody::Plain),
                        images: images.iter().map(|image| image.id.clone()).collect(),
                        body: body.clone(),
                        annotations: annotations.clone(),
                        fork_id: fork_id.clone(),
                        duration_ms: *duration_ms,
                    }
                },
            )
            .collect();
        if *self.messages == messages && self.locale == locale {
            return false;
        }
        let answers_changed = self
            .messages
            .iter()
            .filter(|row| matches!(row.body, MessageBody::Answers(_)))
            .ne(messages
                .iter()
                .filter(|row| matches!(row.body, MessageBody::Answers(_))));
        let old_len = self.messages.len();
        let old_offset =
            old_start.and_then(|old_start| messages.iter().position(|row| row.id == old_start));
        match old_offset {
            Some(prepended) => {
                if prepended > 0 {
                    self.list.splice(0..0, prepended);
                }
                let shared = old_len.min(messages.len() - prepended);
                if prepended + old_len != messages.len() {
                    self.list.splice(
                        prepended + shared..prepended + old_len,
                        messages.len() - prepended - shared,
                    );
                }
                if prepended > 0 {
                    self.list.remeasure_items(0..prepended + 1);
                }
                if messages.len() > prepended + shared {
                    // The preceding row's spacing can change when a row is appended.
                    self.list
                        .remeasure_items((prepended + shared).saturating_sub(1)..messages.len());
                }
                if prepended + old_len > messages.len() {
                    self.list
                        .remeasure_items(messages.len() - 1..messages.len());
                }
                for (index, (old, new)) in
                    self.messages.iter().zip(&messages[prepended..]).enumerate()
                {
                    if old != new {
                        self.search_text.remove(&new.id);
                        let index = prepended + index;
                        self.list
                            .remeasure_items(index..(index + 2).min(messages.len()));
                    }
                }
            }
            None => {
                self.search_text.clear();
                self.list.displayed_range.set(None);
                self.list.reset(messages.len());
                self.list
                    .splice_focusable(messages.len()..messages.len(), [self.composer.clone()]);
                self.list.set_follow_mode(FollowMode::Tail);
            }
        }
        if answers_changed {
            for (index, _) in messages
                .iter()
                .enumerate()
                .filter(|(_, row)| matches!(row.body, MessageBody::Questions { .. }))
            {
                self.list.remeasure_items(index..index + 1);
            }
        }
        if old_offset != Some(0) || old_len != messages.len() {
            // Spliced rows have no height yet. Keep existing height hints while
            // giving new offscreen rows a range that the scrollbar can navigate.
            self.list
                .state
                .clone()
                .with_uniform_item_height(px(MESSAGE_HEIGHT_HINT));
        }
        if self.locale != locale {
            self.locale = locale;
            self.list.remeasure();
        }
        if let Some((id, offset)) = self.pending_anchor
            && let Ok(item_ix) = messages.binary_search_by_key(&id, |row| row.id)
        {
            self.list.scroll_to(ListOffset {
                item_ix,
                offset_in_item: offset,
            });
            self.pending_anchor = None;
        }
        self.search_text
            .retain(|id, _| messages.binary_search_by_key(id, |row| row.id).is_ok());
        self.expanded_messages
            .borrow_mut()
            .retain(|(id, _)| messages.binary_search_by_key(id, |row| row.id).is_ok());
        self.turn_toggles
            .borrow_mut()
            .retain(|id, _| messages.binary_search_by_key(id, |row| row.id).is_ok());
        self.text_cache
            .borrow_mut()
            .retain(|(id, _), _| messages.binary_search_by_key(id, |row| row.id).is_ok());
        self.messages = Rc::new(messages);
        if self.rebuild_turn_metrics() {
            self.list.remeasure();
        }
        true
    }
}

impl Transcript {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn element(
        &self,
        flight: Option<super::send_motion::Flight>,
        cx: &App,
        can_fork: bool,
        action: message::ActionHandler,
        mut footer: impl FnMut(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> AnyElement {
        let messages = self.messages.clone();
        let find_row = self.find_row;
        let query = self
            .find_cache
            .as_ref()
            .map(|(_, query, _)| query.clone())
            .unwrap_or_default();
        let current_match = self
            .find_current
            .and_then(|current| self.find_cache.as_ref()?.2.get(current))
            .cloned();
        let expanded_messages = self.expanded_messages.clone();
        let text_cache = self.text_cache.clone();
        let usage = self.usage.clone();
        let turn_groups = self.turn_groups.clone();
        let turn_toggles = self.turn_toggles.clone();
        let image_status = self.image_status.clone();
        let locale = self.locale;
        let cwd = self.cwd.clone();
        let activities = self.activities.clone();
        let attachments = self.attachments.clone();
        if messages.is_empty() && !activities.is_empty() {
            let state = self.activity_scroll.clone();
            let expanded = self.expanded_activities.clone();
            let rows = list(
                self.activity_scroll.state.clone(),
                move |index, window, cx| {
                    if index == activities.len() {
                        return footer(window, cx);
                    }
                    let (after, _) = &activities[index];
                    super::reading_container()
                        .py_1()
                        .child(super::reading_column().child(super::activity::group(
                            (*after, index),
                            &activities[index..index + 1],
                            &cwd,
                            locale,
                            cx,
                            &expanded,
                            &state,
                            index,
                            &action,
                        )))
                        .into_any_element()
                },
            )
            .flex_1()
            .min_h_0();
            return div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(rows)
                .child(Scrollbar::vertical(&self.activity_scroll))
                .into_any_element();
        }
        let expanded = self.expanded_activities.clone();
        let state = self.list.clone();
        let document = list(self.list.state.clone(), move |index, window, cx| {
            if index == messages.len() {
                let input = footer(window, cx);
                return div()
                    .when(messages.is_empty(), |row| {
                        row.child(super::reading_container().child(
                            super::reading_column().children(activities.iter().enumerate().map(
                                |(index, step @ (after, _))| {
                                    super::activity::group(
                                        (*after, index),
                                        std::slice::from_ref(step),
                                        &cwd,
                                        locale,
                                        cx,
                                        &expanded,
                                        &state,
                                        messages.len(),
                                        &action,
                                    )
                                },
                            )),
                        ))
                    })
                    .child(input)
                    .into_any_element();
            }
            let Row {
                id,
                role,
                text: _,
                markdown: _,
                images,
                ..
            } = &messages[index];
            let turn_meta = turn_groups.for_row(index);
            let turn_expanded = turn_meta.is_none_or(|meta| {
                !meta.collapsible
                    || find_row.is_some_and(|row| row >= meta.first_ix && row <= meta.final_ix)
                    || turn_toggles
                        .borrow()
                        .get(&meta.first_id)
                        .copied()
                        .unwrap_or(!meta.default_collapsed)
            });
            if let Some(meta) = turn_meta
                && !turn_expanded
                && *role != MessageRole::User
                && index < meta.final_ix
            {
                if meta.has_mid_user && index == meta.first_ix {
                    return super::reading_container()
                        .id(("message", *id))
                        .pt(row_top_gap(
                            &messages,
                            &turn_groups,
                            meta.first_ix,
                            false,
                            false,
                        ))
                        .child(super::reading_column().child(message::turn_duration(
                            meta.first_id,
                            meta.duration_ms,
                            meta.collapsible,
                            false,
                            &turn_toggles,
                            &state,
                            meta.first_ix..meta.final_ix + 1,
                            locale,
                            cx,
                        )))
                        .into_any_element();
                }
                return div().into_any_element();
            }
            let start = index.checked_sub(1).map_or(0, |prev| {
                activities.partition_point(|(after, _)| *after <= messages[prev].id)
            });
            let end = if index + 1 == messages.len() {
                activities.len()
            } else {
                activities.partition_point(|(after, _)| after <= id)
            };
            let before_end =
                activities[start..end].partition_point(|(after, _)| after <= id) + start;
            let has_activity_before = start < before_end && turn_expanded;
            let has_activity_after = before_end < end;
            if message::hidden(&messages[index], &messages) {
                return div()
                    .when(start < end, |column| {
                        column.child(super::reading_container().py_1().child(
                            super::reading_column().child(super::activity::group(
                                (*id, start),
                                &activities[start..end],
                                &cwd,
                                locale,
                                cx,
                                &expanded,
                                &state,
                                index,
                                &action,
                            )),
                        ))
                    })
                    .into_any_element();
            }
            let top_gap = row_top_gap(
                &messages,
                &turn_groups,
                index,
                turn_expanded,
                has_activity_before,
            );
            let body = message::body(
                &messages[index],
                &messages,
                locale,
                &query,
                current_match
                    .as_ref()
                    .filter(|(row, _)| *row == index)
                    .map(|(_, range)| range.clone()),
                &expanded_messages,
                &state,
                index,
                &text_cache,
                action.clone(),
                window,
                cx,
            );
            let show_actions = row_shows_actions(&messages, &turn_groups, index);
            let collapsed_files = turn_meta
                .filter(|meta| !turn_expanded && index == meta.final_ix && !meta.files.is_empty())
                .map(|meta| {
                    message::turn_files_card(
                        meta.first_id,
                        &meta.files,
                        &cwd,
                        locale,
                        action.clone(),
                        cx,
                    )
                });
            let action_row = show_actions.then(|| {
                message::actions(
                    &messages[index],
                    usage.get(id),
                    can_fork,
                    locale,
                    action.clone(),
                    cx,
                )
            });
            let actions_inside_message = show_actions && collapsed_files.is_none();
            let (body, trailing_actions) = if actions_inside_message {
                (
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(body)
                        .children(action_row)
                        .into_any_element(),
                    None,
                )
            } else {
                (body, action_row)
            };
            let user_bubble = *role == MessageRole::User;
            let message = div()
                .id(("message-content", *id))
                .test_support()
                .max_w_full()
                .when(actions_inside_message, |message| {
                    message.group(message::ACTION_HOVER_GROUP)
                })
                .when(find_row == Some(index), |message| {
                    message
                        .rounded_md()
                        .bg(cx.theme().sidebar_accent)
                        .border_1()
                        .border_color(cx.theme().primary)
                })
                .flex()
                .flex_col()
                .gap_2()
                .text_size(super::content_font_size(cx))
                .line_height((super::content_font_size(cx) * 1.5).max(px(25.)))
                .min_w_0()
                .when(user_bubble, |message| {
                    message
                        .max_w(relative(0.85))
                        .px_3()
                        .py_2()
                        .rounded(px(14.))
                        .bg(super::color(super::palette(cx).user_bubble))
                })
                .children(images.iter().map(|id| {
                    if let Some(attachment) = attachments.get(id) {
                        let image = attachment.image.clone();
                        let native = attachment.size;
                        let rem = window.rem_size();
                        let width = (rem * 24.).min(native.width / native.height * (rem * 16.));
                        image_thumbnail(image.clone(), native, width)
                            .id(SharedString::from(format!("open-image/{id}")))
                            .test_support()
                            .when(user_bubble, |tile| tile.self_end())
                            .cursor_pointer()
                            .on_click(move |_, window, cx| {
                                open_image(image.clone(), native, locale, window, cx);
                            })
                            .into_any_element()
                    } else {
                        let image_id = id.clone();
                        let action = action.clone();
                        let (loading, removed) = image_status.get(id).copied().unwrap_or_default();
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(if removed {
                                locale.text("Image has been removed", "图片已被移除")
                            } else if loading {
                                locale.text("Loading image…", "正在加载图片…")
                            } else {
                                locale.text("Image preview unavailable", "图片预览暂不可用")
                            })
                            .when(!removed && !loading, |tile| {
                                tile.child(
                                    Button::new(SharedString::from(format!("retry-image/{id}")))
                                        .small()
                                        .outline()
                                        .label(locale.text("Retry", "重试"))
                                        .on_click(move |_, window, cx| {
                                            action(
                                                crate::tray::Action::RetryImage(image_id.clone()),
                                                window,
                                                cx,
                                            )
                                        }),
                                )
                            })
                            .into_any_element()
                    }
                }))
                .child(body);
            let turn_header = turn_meta.and_then(|meta| {
                let at_head = (turn_expanded && index == meta.first_ix)
                    || (!turn_expanded && !meta.has_mid_user && index == meta.final_ix);
                (at_head && (meta.duration_ms.is_some() || meta.collapsible)).then(|| {
                    message::turn_duration(
                        meta.first_id,
                        meta.duration_ms,
                        meta.collapsible,
                        turn_expanded,
                        &turn_toggles,
                        &state,
                        meta.first_ix..meta.final_ix + 1,
                        locale,
                        cx,
                    )
                })
            });
            let message_block = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .when(user_bubble, |row| row.items_end())
                .when(user_bubble && has_activity_before, |row| row.mt_1())
                .child(super::send_motion::bubble(
                    message.into_any_element(),
                    flight
                        .as_ref()
                        .filter(|flight| user_bubble && flight.matches(*id, &messages[index].text))
                        .cloned(),
                ));
            let content_section = if let Some(files_card) = collapsed_files {
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .when(trailing_actions.is_some(), |section| {
                        section.group(message::ACTION_HOVER_GROUP)
                    })
                    .child(message_block)
                    .child(div().mt_3().child(files_card))
                    .children(trailing_actions)
                    .into_any_element()
            } else {
                message_block.into_any_element()
            };
            super::reading_container()
                .id(("message", *id))
                .pt(top_gap)
                .when(index + 1 == messages.len(), |row| row.pb(BOTTOM_PADDING))
                .child(
                    super::reading_column()
                        .id(("message-column", *id))
                        .test_support()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(turn_header)
                        .when(has_activity_before, |column| {
                            column.child(super::activity::group(
                                (*id, start),
                                &activities[start..before_end],
                                &cwd,
                                locale,
                                cx,
                                &expanded,
                                &state,
                                index,
                                &action,
                            ))
                        })
                        .child(content_section)
                        .when(has_activity_after, |column| {
                            column.child(super::activity::group(
                                (*id, before_end),
                                &activities[before_end..end],
                                &cwd,
                                locale,
                                cx,
                                &expanded,
                                &state,
                                index,
                                &action,
                            ))
                        }),
                )
                .into_any_element()
        })
        .flex_1()
        .min_h_0();

        let state = &self.list;
        // New rows have provisional heights until the list lays them out.
        let (overflow, away) = self.measured_scroll.get();
        let measured_scroll = self.measured_scroll.clone();
        let scroll_offset = state.scroll_px_offset_for_scrollbar().y;
        let has_marks = self
            .messages
            .iter()
            .any(|row| row.role == MessageRole::User);
        let capacity = outline_capacity(state.viewport_bounds().size);
        let show_outline = overflow && has_marks && capacity > 0;
        if !show_outline {
            self.outline_hover.set(None);
        }
        let observed = state.clone();
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(document)
            .child(Scrollbar::vertical(state))
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        // The list measures its visible rows during prepaint.
                        let scrollable = observed.max_offset_for_scrollbar().y > px(2.);
                        let above_end = scrollable && scroll_remaining(&observed) > px(2.);
                        measured_scroll.set((scrollable, above_end));
                        let next_capacity = outline_capacity(observed.viewport_bounds().size);
                        if (scrollable, above_end) != (overflow, away)
                            || (scrollable && has_marks && next_capacity != capacity)
                            || (show_outline
                                && observed.scroll_px_offset_for_scrollbar().y != scroll_offset)
                        {
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when(show_outline, |viewport| {
                viewport.child(self.outline(capacity, locale, cx))
            })
            .when(away, |viewport| {
                viewport.child(
                    div()
                        .absolute()
                        .bottom_3()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(end_button(state, locale, cx)),
                )
            })
            .into_any_element()
    }

    fn outline(&self, capacity: usize, locale: Locale, cx: &App) -> impl IntoElement {
        let palette = super::palette(cx);
        let highlight = super::color(palette.strong);
        let mut idle = super::color(palette.faint);
        idle.l *= 0.75;
        let hovered = self.outline_hover.get();
        let bounds = self.list.viewport_bounds();
        let marks: Vec<_> = self
            .messages
            .iter()
            .enumerate()
            .filter(|(_, row)| row.role == MessageRole::User)
            .collect();
        let stride = marks.len().div_ceil(capacity).max(1);
        let marks: Vec<_> = marks.into_iter().step_by(stride).collect();
        let hovered_mark = marks.iter().position(|(_, row)| Some(row.id) == hovered);
        div().absolute().left(px(20.)).top(relative(0.5)).child(
            div()
                .flex()
                .flex_col()
                .relative()
                .bottom(px(marks.len() as f32 * 4.))
                .children(
                    marks
                        .iter()
                        .copied()
                        .enumerate()
                        .map(|(mark, (index, row))| {
                            let state = self.list.clone();
                            let hover = self.outline_hover.clone();
                            let row_id = row.id;
                            let active = hovered_mark == Some(mark);
                            let distance = hovered_mark.map_or(4, |hovered| hovered.abs_diff(mark));
                            let width = OUTLINE_TICK_WIDTHS[distance.min(4)];
                            // A sampled marker owns the turns until the next displayed marker.
                            // The top row can be a reply or the trailing activity/composer row;
                            // its user message need not still have measured bounds.
                            let next = marks.get(mark + 1).map(|(index, _)| *index);
                            let on_screen = outline_turn_visible(
                                index,
                                next,
                                state.logical_scroll_top().item_ix,
                                state.bounds_for_item(index).is_some_and(|item| {
                                    item.top() < bounds.bottom() && item.bottom() > bounds.top()
                                }),
                            );
                            div()
                                .id(("message-jump", row.id))
                                .relative()
                                .flex_none()
                                .child(
                                    Button::new("tick")
                                        .text()
                                        .w(px(OUTLINE_TICK_WIDTHS[0]))
                                        .h(px(8.))
                                        .justify_start()
                                        .p_0()
                                        .accessibility_label(
                                            locale.text("Jump to user message", "跳到用户消息"),
                                        )
                                        .on_hover(move |inside, window, _| {
                                            if *inside {
                                                hover.set(Some(row_id));
                                            } else if hover.get() == Some(row_id) {
                                                hover.set(None);
                                            }
                                            window.refresh();
                                        })
                                        .on_click(move |_, window, _| {
                                            state.scroll_to(ListOffset {
                                                item_ix: index,
                                                offset_in_item: px(0.),
                                            });
                                            window.refresh();
                                        })
                                        .child(OutlineTick {
                                            width,
                                            color: if active
                                                || (hovered_mark.is_none() && on_screen)
                                            {
                                                highlight
                                            } else {
                                                idle
                                            },
                                        }),
                                )
                                .when(active, |tick| {
                                    let asked =
                                        row.text.split_whitespace().collect::<Vec<_>>().join(" ");
                                    let reply = self.messages[index + 1..]
                                        .iter()
                                        .take_while(|row| row.role != MessageRole::User)
                                        .filter(|row| row.markdown)
                                        .map(|row| {
                                            meerkat_presentation::markdown::plain_text(&row.text)
                                        })
                                        .filter(|text| !text.is_empty())
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    let reply = if reply.is_empty() {
                                        locale.text("No reply yet", "尚无回复").to_owned()
                                    } else if let Some((at, _)) = reply.char_indices().nth(240) {
                                        format!("{}…", &reply[..at])
                                    } else {
                                        reply
                                    };
                                    tick.child(
                                        div()
                                            .absolute()
                                            .left(px(OUTLINE_TICK_WIDTHS[0] + 10.))
                                            .top(px(-18.))
                                            .w(px(328.))
                                            .px(px(14.))
                                            .py(px(10.))
                                            .rounded(px(12.))
                                            .shadow_md()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.))
                                            .border_1()
                                            .border_color(super::color(palette.border))
                                            .bg(super::color(palette.popover))
                                            .text_color(super::color(palette.strong))
                                            .text_sm()
                                            .child(
                                                div()
                                                    .font_weight(FontWeight::BOLD)
                                                    .truncate()
                                                    .child(asked),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(super::color(palette.muted))
                                                    .line_clamp(3)
                                                    .child(reply),
                                            ),
                                    )
                                })
                        }),
                ),
        )
    }
}

#[derive(IntoElement)]
struct OutlineTick {
    width: f32,
    color: Hsla,
}

impl RenderOnce for OutlineTick {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let duration = if window.is_visible() {
            std::time::Duration::from_millis(150)
        } else {
            std::time::Duration::ZERO
        };
        let width = transition(
            "tick-width",
            self.width,
            Transition::new(duration),
            window,
            cx,
        );
        div().w_full().h(px(8.)).relative().child(
            div()
                .absolute()
                .left_0()
                .top(px(3.25))
                .w(px(width))
                .h(px(1.5))
                .rounded_full()
                .bg(self.color),
        )
    }
}

fn outline_turn_visible(
    start: usize,
    next: Option<usize>,
    viewport_top: usize,
    start_on_screen: bool,
) -> bool {
    start_on_screen || (start <= viewport_top && next.is_none_or(|end| viewport_top < end))
}

fn outline_capacity(viewport: Size<Pixels>) -> usize {
    if viewport.width < px(READING_COLUMN + 2. * (OUTLINE_ROOM + SCROLLBAR_GUTTER)) {
        return 0;
    }
    // Leave 12 points above and below the user message markers.
    (((viewport.height.as_f32() - 24.) / 8.).floor() as usize).min(24)
}

fn scroll_remaining(state: &ListState) -> Pixels {
    state.max_offset_for_scrollbar().y + state.scroll_px_offset_for_scrollbar().y
}

fn end_button(state: &ListState, locale: Locale, cx: &App) -> Button {
    let state = state.clone();
    let label = locale.text("Back to bottom", "回到底部");
    Button::new("transcript-end")
        .small()
        .outline()
        .rounded_full()
        .shadow_md()
        .bg(cx.theme().popover)
        .icon(IconName::ArrowDown)
        .label(label)
        .accessibility_label(label)
        .tooltip(label)
        .on_click(move |_, window, _| {
            state.scroll_to_end();
            window.refresh();
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn turn_metrics_put_duration_on_first_reply_and_tokens_on_last_reply() {
        let mut transcript = Transcript::new();
        let user = MessageView {
            role: MessageRole::User,
            text: "Question".into(),
            images: vec![],
            annotations: vec![],
            fork_id: None,
            turn_start: true,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        let assistant = MessageView {
            role: MessageRole::Assistant,
            text: "Reply".into(),
            images: vec![],
            annotations: vec![],
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        let mut fallback_last = assistant.clone();
        fallback_last.duration_ms = Some(12_000);
        transcript.turns = vec![meerkat_protocol::view::TurnUsage {
            after: 4,
            native_turn_id: None,
            duration_ms: Some(161_000),
            tokens: Some(meerkat_protocol::view::TokenUsage {
                input: 100_000,
                cache_read: 0,
                cache_write: 0,
                output: 5_000,
                reasoning: 0,
            }),
        }];
        transcript.update_messages(
            [
                (1, &user),
                (2, &assistant),
                (3, &assistant),
                (4, &user),
                (5, &assistant),
                (6, &fallback_last),
            ]
            .into_iter(),
            Locale::Chinese,
        );
        let first_turn = transcript.turn_groups.for_row(1).unwrap();
        assert_eq!(first_turn.first_id, 2);
        assert_eq!(first_turn.first_ix, 1);
        assert_eq!(first_turn.final_ix, 2);
        assert_eq!(first_turn.duration_ms, Some(161_000));
        assert!(first_turn.collapsible && first_turn.default_collapsed);
        assert_eq!(transcript.usage.get(&2), None);
        assert!(transcript.usage.get(&3).is_some());
        // Second turn has no TurnUsage entry, so duration falls back to the last reply's duration_ms.
        let second_turn = transcript.turn_groups.for_row(4).unwrap();
        assert_eq!(second_turn.first_id, 5);
        assert_eq!(second_turn.first_ix, 4);
        assert_eq!(second_turn.final_ix, 5);
        assert_eq!(second_turn.duration_ms, Some(12_000));
        assert!(second_turn.collapsible && second_turn.default_collapsed);
    }

    #[::core::prelude::v1::test]
    fn row_spacing_distinguishes_turns_replies_and_continuations() {
        let make = |id, role, body| Row {
            id,
            role,
            text: String::new().into(),
            markdown: role == MessageRole::Assistant && matches!(body, MessageBody::Plain),
            images: vec![],
            body,
            annotations: vec![],
            fork_id: None,
            duration_ms: None,
        };
        let rows = vec![
            make(1, MessageRole::User, MessageBody::Plain),
            make(2, MessageRole::Assistant, MessageBody::Plain),
            make(3, MessageRole::Assistant, MessageBody::Plain),
            make(
                4,
                MessageRole::Assistant,
                MessageBody::Notice(meerkat_protocol::view::MessageNotice::Interrupted),
            ),
            make(5, MessageRole::Assistant, MessageBody::Plain),
            make(6, MessageRole::User, MessageBody::Plain),
        ];
        let empty = TurnGroups::default();
        assert_eq!(row_top_gap(&rows, &empty, 0, true, false), TOP_PADDING);
        assert_eq!(row_top_gap(&rows, &empty, 1, true, false), REPLY_GAP);
        assert_eq!(row_top_gap(&rows, &empty, 2, true, false), CONTINUATION_GAP);
        assert_eq!(row_top_gap(&rows, &empty, 3, true, false), CONTINUATION_GAP);
        assert_eq!(row_top_gap(&rows, &empty, 4, true, false), MESSAGE_GAP);
        // After an assistant row with bottom hover actions, a new user turn needs less extra top padding.
        assert_eq!(row_top_gap(&rows, &empty, 5, true, false), MESSAGE_GAP);

        // Inside an expanded multi-step turn, intermediate steps use compact PROCESS_GAP without action bars.
        let mut grouped = TurnGroups {
            turns: vec![TurnMeta {
                first_id: 2,
                first_ix: 1,
                final_ix: 4,
                duration_ms: Some(10_000),
                collapsible: true,
                default_collapsed: true,
                has_mid_user: false,
                files: vec![],
            }],
            by_row: vec![None, Some(0), Some(0), Some(0), Some(0), None],
        };
        assert!(!row_shows_actions(&rows, &grouped, 1));
        assert!(!row_shows_actions(&rows, &grouped, 2));
        assert!(row_shows_actions(&rows, &grouped, 4));
        assert_eq!(row_top_gap(&rows, &grouped, 1, true, false), REPLY_GAP);
        assert_eq!(row_top_gap(&rows, &grouped, 2, true, false), PROCESS_GAP);
        assert_eq!(row_top_gap(&rows, &grouped, 4, true, false), PROCESS_GAP);
        assert_eq!(row_top_gap(&rows, &grouped, 4, false, false), REPLY_GAP);
        grouped.turns[0].has_mid_user = true;
        assert_eq!(row_top_gap(&rows, &grouped, 4, false, false), REPLY_GAP);
    }

    #[::core::prelude::v1::test]
    fn outline_keeps_the_turn_lit_while_reading_its_reply() {
        assert!(outline_turn_visible(2, Some(8), 6, false));
        assert!(!outline_turn_visible(2, Some(8), 8, false));
        assert!(outline_turn_visible(8, Some(12), 8, true));
        // Both turns light up when the next prompt enters the viewport.
        assert!(outline_turn_visible(2, Some(8), 6, false));
        assert!(outline_turn_visible(8, Some(12), 6, true));
        assert!(!outline_turn_visible(12, None, 6, false));
        // The final turn also owns trailing activity and the inline composer.
        assert!(outline_turn_visible(12, None, 20, false));
        // Sampling several turns into one marker must not leave a dark gap.
        assert!(outline_turn_visible(2, Some(12), 10, false));
    }

    #[::core::prelude::v1::test]
    fn unopened_messages_reserve_scroll_range_without_layout() {
        let mut transcript = Transcript::new();
        let message = MessageView {
            role: MessageRole::Assistant,
            text: "A wrapped message".into(),
            images: Vec::new(),
            annotations: Vec::new(),
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: MessageBody::Plain,
        };
        transcript.update_messages((1000..11000).map(|id| (id, &message)), Locale::English);
        let initial = transcript.list.max_offset_for_scrollbar().y;
        assert!(
            initial > px(100_000.),
            "offscreen messages need height estimates"
        );
        transcript.list.scroll_to(ListOffset {
            item_ix: 5000,
            offset_in_item: px(8.),
        });
        transcript.update_messages((0..11001).map(|id| (id, &message)), Locale::English);
        assert!(transcript.list.max_offset_for_scrollbar().y > initial);
        assert_eq!(transcript.reading_anchor(), Some((6000, px(8.))));
    }

    #[::core::prelude::v1::test]
    fn find_counts_matching_messages_and_reveals_a_message_outside_the_viewport() {
        let mut transcript = Transcript::new();
        transcript.messages = Rc::new(
            (0..1000)
                .map(|id| Row {
                    id,
                    role: MessageRole::Assistant,
                    text: if id == 700 {
                        "Needle and NEEDLE".into()
                    } else {
                        "Other".into()
                    },
                    markdown: false,
                    images: vec![],
                    body: MessageBody::Plain,
                    annotations: vec![],
                    fork_id: None,
                    duration_ms: None,
                })
                .collect(),
        );
        transcript.list.reset(1001);
        assert_eq!(transcript.find("needle", Some(0), true), 2);
        assert_eq!(transcript.find_row, Some(700));
        assert_eq!(transcript.list.logical_scroll_top().item_ix, 700);
        assert_eq!(transcript.find("missing", None, true), 0);
        assert_eq!(transcript.find_row, None);
        assert_eq!(transcript.find("", None, false), 0);
    }

    #[::core::prelude::v1::test]
    fn prepending_history_keeps_the_same_visible_message_and_pixel_offset() {
        let mut transcript = Transcript::new();
        let message = MessageView {
            role: MessageRole::Assistant,
            text: "A wrapped message".into(),
            images: Vec::new(),
            annotations: Vec::new(),
            fork_id: None,
            turn_start: false,
            turn_end: false,
            duration_ms: None,
            body: meerkat_protocol::view::MessageBody::Plain,
        };
        transcript.update_messages((250..1250).map(|id| (id, &message)), Locale::English);
        transcript.list.scroll_to(ListOffset {
            item_ix: 520,
            offset_in_item: px(8.),
        });

        assert!(transcript.update_messages((0..1251).map(|id| (id, &message)), Locale::English));
        let anchor = transcript.list.logical_scroll_top();
        assert_eq!(transcript.list.item_count(), 1252);
        assert_eq!(transcript.messages[anchor.item_ix].id, 770);
        assert_eq!(anchor.offset_in_item, px(8.));

        let mut reopened = Transcript::new();
        reopened.restore_anchor(transcript.reading_anchor());
        reopened.update_messages((900..1300).map(|id| (id, &message)), Locale::English);
        assert_eq!(reopened.pending_anchor, Some((770, px(8.))));
        reopened.update_messages((500..1300).map(|id| (id, &message)), Locale::English);
        assert_eq!(reopened.reading_anchor(), Some((770, px(8.))));
        assert_eq!(reopened.pending_anchor, None);
    }
}
