//! What Mission Control shows: a card per tab with its panes laid out as split, each pane's
//! session with what it is doing or waits for and the last thing said in it, and the
//! sessions in no tab that wait on the user or just finished a turn. Read from what is
//! already loaded: nothing here subscribes or asks a Host for anything.
use super::State;
use super::panes::PaneRect;
use super::sessions::Selection;
use super::tabs::Place;
use crate::session_list::{self, Status};
#[cfg(test)]
use meerkat_protocol::view::Provider;
use meerkat_protocol::view::{
    AttentionNotice, ClientOperation, HostId, MessageRole, MessageView, NoticeKind, NoticeLocation,
    ObservationOperation, PendingKind, SessionSummary,
};
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Mission Control being open, with the item chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mission {
    /// Into [`State::mission_items`]; [`State::mission_index`] keeps it in range.
    pub index: usize,
}

/// What Mission Control's choice stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MissionTarget {
    /// A pane of a tab.
    Pane(Selection),
    /// A session in no tab, by its Host and the ID of its notice.
    Outside(HostId, String),
}

/// How a pane is marked: waiting on the user, done with a turn, or neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneTone {
    Waiting,
    Finished,
    Plain,
}

/// What a session waits on the user for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitKind {
    Approval,
    Answer,
    /// Claude's plan, to be carried out or not.
    Plan,
}

/// What a pane's session is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MissionStatus {
    /// For how long, when the Host says since when.
    Running(Option<Duration>),
    Waiting(WaitKind),
    ToReview,
    /// When it last changed.
    Done(Option<SystemTime>),
    /// A new thread not sent yet.
    Draft,
    /// A session the Host no longer lists.
    Gone,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MissionPane {
    pub pane: Selection,
    /// Its place in the tab, as fractions of the tab's room.
    pub rect: PaneRect,
    pub title: String,
    pub status: MissionStatus,
    /// The last thing said or done in it, on one line; empty when its messages are not loaded.
    pub last: String,
    pub tone: PaneTone,
}

/// Where a tab's card says it belongs, as the tab strip groups it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabPlaceLabel {
    /// Sessions of several Hosts.
    Multi,
    /// A project of a Host, by its ID.
    Project(HostId, String),
    Host(HostId),
    /// Drafts only.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MissionCard {
    pub tab: Selection,
    pub title: String,
    pub place: TabPlaceLabel,
    /// Left to right, top to bottom.
    pub panes: Vec<MissionPane>,
    /// The tab shown.
    pub current: bool,
}

/// The latest unhandled notice for a session outside the open tabs.
#[derive(Clone, Debug, PartialEq)]
pub struct OutsideItem {
    pub host: HostId,
    pub notice: AttentionNotice,
    pub title: String,
    /// It waits for an approval or an answer, rather than having stopped.
    pub waiting: bool,
    /// This notification opens a Meerkat session.
    pub reachable: bool,
}

fn at_ms(ms: i64) -> Option<SystemTime> {
    Some(UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).ok()?))
}

/// `text` on one line, its runs of white space made single spaces.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl State {
    /// What a tab or pane is called: its session's title, a new thread, or a Fork of
    /// its original.
    pub fn pane_title(&self, pane: &Selection) -> String {
        let locale = self.locale();
        let new = || locale.text("New Thread", "新会话").to_owned();
        match pane {
            Selection::Session { host_id, address } => self
                .tab_label(host_id, address)
                .map_or_else(new, |summary| session_list::title(summary, locale)),
            Selection::Draft(id) => {
                let source = self.chat.drafts.get(id).and_then(|draft| {
                    let source = draft.origin.source()?;
                    self.tab_label(&draft.host_id, source)
                });
                match source {
                    Some(source) => format!(
                        "{}{}",
                        session_list::title(source, locale),
                        locale.text(" (Fork)", "（Fork）")
                    ),
                    None => new(),
                }
            }
        }
    }

    /// A card for every tab, in the tab strip's order.
    pub fn mission_cards(&self) -> Vec<MissionCard> {
        let active = self.active_tab();
        self.tab_order()
            .into_iter()
            .map(|tab| MissionCard {
                title: self.pane_title(&self.pane_shown(&tab)),
                place: match self.tab_place(&tab) {
                    Place::Multi => TabPlaceLabel::Multi,
                    Place::Host(host, Some(project)) => TabPlaceLabel::Project(host, project),
                    Place::Host(host, None) => TabPlaceLabel::Host(host),
                    Place::Nowhere => TabPlaceLabel::None,
                },
                panes: self
                    .layout_of(&tab)
                    .rects()
                    .into_iter()
                    .map(|rect| self.mission_pane(rect))
                    .collect(),
                current: active.as_ref() == Some(&tab),
                tab,
            })
            .collect()
    }

    fn mission_pane(&self, rect: PaneRect) -> MissionPane {
        let pane = rect.pane.clone();
        let status = match &pane {
            Selection::Draft(_) => MissionStatus::Draft,
            Selection::Session { host_id, address } => match self.summary(host_id, address) {
                Some(summary) => self.mission_status(&pane, summary),
                None => MissionStatus::Gone,
            },
        };
        let tone = match status {
            MissionStatus::Waiting(_) => PaneTone::Waiting,
            MissionStatus::ToReview | MissionStatus::Done(_) => PaneTone::Finished,
            MissionStatus::Running(_) | MissionStatus::Draft | MissionStatus::Gone => {
                PaneTone::Plain
            }
        };
        MissionPane {
            title: self.pane_title(&pane),
            last: self.last_said(&pane),
            status,
            tone,
            rect,
            pane,
        }
    }

    fn mission_status(&self, pane: &Selection, summary: &SessionSummary) -> MissionStatus {
        let state = &summary.state;
        match session_list::status(summary) {
            Status::NeedsInput => MissionStatus::Waiting(self.wait_kind(pane, summary)),
            Status::Running => MissionStatus::Running(
                state
                    .running_since_ms
                    .and_then(at_ms)
                    .and_then(|since| SystemTime::now().duration_since(since).ok()),
            ),
            Status::ToReview => MissionStatus::ToReview,
            Status::Done | Status::Archived => MissionStatus::Done(at_ms(summary.updated_ms)),
        }
    }

    /// What `summary` waits for: a plan when its loaded requests hold one, else an
    /// approval, else an answer (a Fork offered among them).
    fn wait_kind(&self, pane: &Selection, summary: &SessionSummary) -> WaitKind {
        let plan = self
            .shown_of(pane)
            .and_then(|shown| shown.detail)
            .is_some_and(|detail| detail.pending.iter().any(|p| p.kind == PendingKind::Plan));
        if plan {
            WaitKind::Plan
        } else if summary.state.waiting_approval {
            WaitKind::Approval
        } else {
            WaitKind::Answer
        }
    }

    /// The last message of `pane`'s session with text, or the last step of work done after
    /// it; empty when its messages are not loaded.
    fn last_said(&self, pane: &Selection) -> String {
        let Some(transcript) = self.transcript_of(pane) else {
            return String::new();
        };
        let message: Option<(u64, &MessageView)> = transcript
            .messages()
            .filter(|(_, message)| !message.text.trim().is_empty())
            .last();
        let after = message.map(|(at, _)| at);
        let work = transcript
            .activities()
            .filter(|work| after.is_none_or(|at| work.after > at))
            .filter_map(|work| work.steps.last())
            .map(|step| step.summary.as_str())
            .filter(|summary| !summary.trim().is_empty())
            .last();
        match (work, message) {
            (Some(summary), _) => one_line(summary),
            // The Agent writes Markdown: its marks would read as noise in one line.
            (None, Some((_, message))) if message.role == MessageRole::Assistant => {
                meerkat_presentation::markdown::plain_text(&message.text)
            }
            (None, Some((_, message))) => one_line(&message.text),
            (None, None) => String::new(),
        }
    }

    /// Sessions in no tab with a notice not handled that asks for an approval or an answer,
    /// or tells of a turn finished or failed: by the newest of each, newest first.
    pub fn mission_outside(&self) -> Vec<OutsideItem> {
        self.outside_notices()
            .into_iter()
            .map(|(host, notice, waiting)| OutsideItem {
                host: host.clone(),
                title: self.notice_title(host, notice),
                reachable: notice.location == NoticeLocation::Meerkat,
                notice: notice.clone(),
                waiting,
            })
            .collect()
    }

    /// What [`Self::mission_outside`] lists, by Host, notice and whether it waits on the
    /// user; without titles.
    fn outside_notices(&self) -> Vec<(&HostId, &AttentionNotice, bool)> {
        let mut items: Vec<(&HostId, &AttentionNotice, bool)> = Vec::new();
        for slot in self.hosts.listed() {
            let host = &slot.host_id;
            let Some(page) = self.attention(host) else {
                continue;
            };
            for notice in &page.notices {
                let asks = matches!(notice.kind, NoticeKind::Approval | NoticeKind::Input);
                let finished = matches!(notice.kind, NoticeKind::Completed | NoticeKind::Failed);
                if !(asks || finished) || notice.handled {
                    continue;
                }
                let waiting = asks && !notice.handled;
                if self
                    .tab_of(&Selection::session(host, &notice.session))
                    .is_some()
                {
                    continue;
                }
                items.push((host, notice, waiting));
            }
        }
        // Stable: equal times keep each Host's order, this machine's first.
        items.sort_by_key(|(_, notice, _)| std::cmp::Reverse(notice.at_ms));
        let mut seen = HashSet::new();
        items.retain(|(host, notice, _)| seen.insert((*host, &notice.session)));
        items
    }

    /// What the arrow keys move through: every card's panes in reading order, then the
    /// sessions in no tab.
    pub fn mission_items(&self) -> Vec<MissionTarget> {
        let panes = self
            .mission_cards()
            .into_iter()
            .flat_map(|card| card.panes)
            .map(|pane| MissionTarget::Pane(pane.pane));
        let outside = self
            .mission_outside()
            .into_iter()
            .map(|item| MissionTarget::Outside(item.host, item.notice.id));
        panes.chain(outside).collect()
    }

    /// The item chosen, kept within the list as it changes; 0 when it is empty.
    pub fn mission_index(&self) -> usize {
        let last = self.mission_items().len().saturating_sub(1);
        self.mission
            .as_ref()
            .map_or(0, |mission| mission.index.min(last))
    }

    /// Opens Mission Control, closing what else is popped up, or closes it. Settings has
    /// no use for it.
    pub(super) fn toggle_mission(&mut self) {
        if self.mission.take().is_some() || self.settings_open {
            return;
        }
        self.quick_open = None;
        self.usage_open = false;
        let current = self.active_tab().and_then(|tab| {
            let shown = self.pane_shown(&tab);
            self.mission_items()
                .iter()
                .position(|item| *item == MissionTarget::Pane(shown.clone()))
        });
        self.mission = Some(Mission {
            index: current.unwrap_or(0),
        });
    }

    pub(super) fn step_mission(&mut self, delta: i32) {
        let len = self.mission_items().len();
        if len == 0 || self.mission.is_none() {
            return;
        }
        let at = self.mission_index() as i64 + i64::from(delta);
        let index = at.rem_euclid(len as i64) as usize;
        self.mission = Some(Mission { index });
    }

    /// Moves Mission Control's choice a row of `columns` up (`delta` < 0) or down: through
    /// the tab cards, then the sessions in no tab. Down from a card goes to the card below,
    /// else the last card when a row is below, else the first session in no tab; up from
    /// their first row goes back to the cards' last row. In a tab card, its first pane.
    pub(super) fn step_mission_row(&mut self, delta: i32, columns: usize) {
        if self.mission.is_none() || columns == 0 {
            return;
        }
        let cards: Vec<usize> = self
            .mission_cards()
            .iter()
            .map(|card| card.panes.len())
            .collect();
        let outside = self.mission_outside().len();
        let index = self.mission_index();
        let starts: Vec<usize> = cards
            .iter()
            .scan(0, |at, n| {
                let start = *at;
                *at += n;
                Some(start)
            })
            .collect();
        let panes: usize = cards.iter().sum();
        if index >= panes + outside {
            return;
        }
        let down = delta > 0;
        // The last row's first of `n` laid out `columns` to a row.
        let last_row = |n: usize| (n.saturating_sub(1) / columns) * columns;
        // Down or up a row within `n`, else `None` past its edge.
        let within = |at: usize, n: usize| {
            if down {
                if at + columns < n {
                    Some(at + columns)
                } else if at < last_row(n) {
                    Some(n - 1)
                } else {
                    None
                }
            } else {
                at.checked_sub(columns)
            }
        };
        let card_start = |card: usize| starts[card];
        let next = if index < panes {
            let card = starts
                .iter()
                .rposition(|start| *start <= index)
                .unwrap_or(0);
            match within(card, cards.len()) {
                Some(card) => Some(card_start(card)),
                None if down && outside > 0 => Some(panes),
                None => None,
            }
        } else {
            let item = index - panes;
            match within(item, outside) {
                Some(item) => Some(panes + item),
                None if !down && !cards.is_empty() => {
                    let row = last_row(cards.len());
                    Some(card_start((row + item % columns).min(cards.len() - 1)))
                }
                None => None,
            }
        };
        if let Some(index) = next {
            self.mission = Some(Mission { index });
        }
    }

    /// Marks handled what the sessions in no tab hold: every notice not handled of each
    /// session listed there, on its Host at that Host's revision. Sessions in tabs keep theirs, for their panes' alerts.
    pub(super) fn dismiss_outside(&mut self) {
        let listed: Vec<(HostId, meerkat_protocol::view::SessionAddress)> = self
            .outside_notices()
            .into_iter()
            .map(|(host, notice, _)| (host.clone(), notice.session.clone()))
            .collect();
        let mut asks: Vec<(HostId, u64, Vec<String>)> = Vec::new();
        for slot in self.hosts.listed() {
            let host = &slot.host_id;
            let Some(page) = self.attention(host) else {
                continue;
            };
            let ids: Vec<String> = page
                .notices
                .iter()
                .filter(|notice| !notice.handled)
                .filter(|notice| {
                    listed
                        .iter()
                        .any(|(h, session)| h == host && *session == notice.session)
                })
                .map(|notice| notice.id.clone())
                .collect();
            if !ids.is_empty() {
                asks.push((host.clone(), page.revision, ids));
            }
        }
        for (host, revision, ids) in asks {
            let operation = ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
                source_filter: self.config.external_sessions.source_filter(),
                expected_revision: revision,
                ids,
            });
            let _ = self.hosts.submit(&host, operation);
        }
    }

    pub(super) fn open_mission_target(&mut self, target: MissionTarget) {
        // Somewhere Meerkat cannot go to: Mission Control stays, the notice is not handled.
        if let MissionTarget::Outside(host, id) = &target
            && self
                .notice(host, id)
                .is_none_or(|notice| notice.location != NoticeLocation::Meerkat)
        {
            return;
        }
        self.mission = None;
        match target {
            MissionTarget::Pane(pane) => {
                if let Some(tab) = self.tab_of(&pane) {
                    self.show_tab(tab);
                    self.select_pane(pane);
                }
            }
            MissionTarget::Outside(host, id) => {
                self.jump_to(host, id);
            }
        }
    }

    /// The title of a notice's session, else the project it runs in.
    fn notice_title(&self, host: &HostId, notice: &AttentionNotice) -> String {
        self.summary(host, &notice.session)
            .map(|summary| session_list::title(summary, self.locale()))
            .or_else(|| {
                let cwd = meerkat_presentation::paths::plain_path(&notice.cwd);
                let name = std::path::Path::new(&cwd).file_name()?;
                Some(name.to_string_lossy().into_owned())
            })
            .unwrap_or_default()
    }

    /// What waits on the user, by Agent, title and what for: the panes of the tabs in order,
    /// then the sessions in no tab.
    #[cfg(test)]
    fn waiting_items(&self) -> Vec<(Provider, String, WaitKind)> {
        let panes = self
            .mission_cards()
            .into_iter()
            .flat_map(|card| card.panes)
            .filter_map(|pane| match (pane.status, &pane.pane) {
                (MissionStatus::Waiting(kind), Selection::Session { address, .. }) => {
                    Some((address.provider, pane.title, kind))
                }
                _ => None,
            });
        let outside = self
            .mission_outside()
            .into_iter()
            .filter(|item| item.waiting)
            .map(|item| {
                let kind = match item.notice.kind {
                    NoticeKind::Approval => WaitKind::Approval,
                    _ => WaitKind::Answer,
                };
                (item.notice.session.provider, item.title, kind)
            });
        panes.chain(outside).collect()
    }

    /// How many panes of the tabs wait on the user, and sessions in no tab wait for an
    /// approval or an answer.
    ///
    /// Drawn every frame: reads only each pane's status, not titles or what was said.
    pub fn waiting_count(&self) -> usize {
        let panes = self
            .tab_order()
            .iter()
            .flat_map(|tab| self.panes_of(tab))
            .filter(|pane| match pane {
                Selection::Session { host_id, address } => self
                    .summary(host_id, address)
                    .is_some_and(|summary| session_list::status(summary) == Status::NeedsInput),
                Selection::Draft(_) => false,
            })
            .count();
        let outside = self
            .outside_notices()
            .into_iter()
            .filter(|(_, _, waiting)| *waiting)
            .count();
        panes + outside
    }

    /// The first `n` of what [`Self::waiting_count`] counts.
    #[cfg(test)]
    pub fn waiting_sample(&self, n: usize) -> Vec<(Provider, String, WaitKind)> {
        let mut items = self.waiting_items();
        items.truncate(n);
        items
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{self as f, address, give, key};
    use super::*;
    use crate::state::Side;
    use crate::tray::Action;
    use meerkat_protocol::view::{
        ActivityKind, ClientOperation, ClientReplyPayload, GlobalResource, MessageRole,
        NoticeLocation, ObservationOperation, ResourceKey, SessionResource,
    };

    fn s(id: &str) -> Selection {
        Selection::session(&f::host(), &address(id))
    }

    fn rows(rows: Vec<SessionSummary>) -> (State, tempfile::TempDir) {
        let (mut state, dir) = f::listing(rows, vec![f::project("/p/app", "app")]);
        state.take_worker_commands();
        (state, dir)
    }

    fn idle(id: &str) -> SessionSummary {
        f::summary(&address(id), id)
    }

    fn approving(id: &str) -> SessionSummary {
        let mut summary = idle(id);
        summary.state.running = true;
        summary.state.waiting_approval = true;
        summary
    }

    fn unread(id: &str) -> SessionSummary {
        let mut summary = idle(id);
        summary.state.unread = true;
        summary
    }

    fn pin(state: &mut State, tab: Selection) {
        state.apply(Action::Select(tab));
        state.apply(Action::PinTab);
    }

    /// Puts `pane` to the right of the pane selected.
    fn split(state: &mut State, pane: Selection) {
        split_to(state, pane, Side::Right);
    }

    fn split_to(state: &mut State, pane: Selection, side: Side) {
        state.apply(Action::SplitPane { pane, side });
    }

    fn notices(state: &mut State, notices: Vec<AttentionNotice>) {
        give(
            state,
            ResourceKey::Global(GlobalResource::Attention),
            ClientReplyPayload::Attention(Box::new(f::attention(1, notices))),
        );
    }

    fn notice(id: &str, session: &str, kind: NoticeKind) -> AttentionNotice {
        f::notice(id, &address(session), kind, NoticeLocation::Terminal)
    }

    #[test]
    fn cards_follow_the_tab_order_with_each_panes_rect() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b"), idle("c")]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        pin(&mut state, s("c"));
        let cards = state.mission_cards();
        assert_eq!(
            cards.iter().map(|card| &card.tab).collect::<Vec<_>>(),
            [&s("a"), &s("c")]
        );
        let panes = &cards[0].panes;
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].pane, s("a"));
        let at = |pane: &MissionPane| (pane.rect.x, pane.rect.y, pane.rect.w, pane.rect.h);
        assert_eq!(at(&panes[0]), (0., 0., 0.5, 1.));
        assert_eq!(panes[1].pane, s("b"));
        assert_eq!(at(&panes[1]), (0.5, 0., 0.5, 1.));
        assert_eq!(
            cards[0].place,
            TabPlaceLabel::Project(f::host(), "/p/app".into())
        );
        assert!(!cards[0].current);
        assert!(cards[1].current);
        assert_eq!(cards[1].panes.len(), 1);
    }

    #[test]
    fn a_waiting_pane_is_tone_waiting_and_a_finished_one_finished() {
        let mut running = idle("c");
        running.state.running = true;
        let (mut state, _dir) = rows(vec![approving("a"), unread("b"), running, idle("d")]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        split_to(&mut state, s("c"), Side::Bottom);
        state.apply(Action::Select(s("a")));
        split_to(&mut state, s("d"), Side::Bottom);
        let panes = &state.mission_cards()[0].panes;
        assert_eq!(panes.len(), 4);
        let of = |id: &str| panes.iter().find(|pane| pane.pane == s(id)).unwrap();
        assert_eq!(of("a").tone, PaneTone::Waiting);
        assert_eq!(of("a").status, MissionStatus::Waiting(WaitKind::Approval));
        assert_eq!(of("b").tone, PaneTone::Finished);
        assert_eq!(of("b").status, MissionStatus::ToReview);
        assert_eq!(of("c").tone, PaneTone::Plain);
        assert_eq!(of("c").status, MissionStatus::Running(None));
        assert_eq!(of("d").tone, PaneTone::Finished);
        assert_eq!(
            of("d").status,
            MissionStatus::Done(Some(UNIX_EPOCH + Duration::from_millis(1_000)))
        );
    }

    #[test]
    fn a_session_in_a_pane_is_counted_once() {
        let (mut state, _dir) = rows(vec![idle("a"), approving("b")]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        notices(&mut state, vec![notice("n-1", "b", NoticeKind::Approval)]);
        assert!(state.mission_outside().is_empty());
        assert_eq!(state.waiting_count(), 1);
        assert_eq!(
            state.waiting_sample(3),
            [(Provider::Claude, "b".to_owned(), WaitKind::Approval)]
        );
    }

    #[test]
    fn outside_lists_only_unhandled_notices_of_sessions_in_no_tab() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b"), idle("c"), idle("d")]);
        pin(&mut state, s("a"));
        let mut handled = notice("n-3", "c", NoticeKind::Completed);
        handled.handled = true;
        let mut newer = notice("n-4", "d", NoticeKind::Failed);
        newer.at_ms = 2_000;
        notices(
            &mut state,
            vec![
                notice("n-1", "a", NoticeKind::Approval),
                notice("n-2", "b", NoticeKind::Input),
                handled,
                newer,
                notice("n-5", "e", NoticeKind::Unknown(9)),
            ],
        );
        let outside = state.mission_outside();
        let ids: Vec<_> = outside.iter().map(|item| item.notice.id.as_str()).collect();
        assert_eq!(ids, ["n-4", "n-2"]);
        assert_eq!(outside[0].title, "d");
        assert!(!outside[0].waiting);
        assert!(outside[1].waiting);
    }

    #[test]
    fn waiting_count_adds_panes_and_outside_waiting() {
        let (mut state, _dir) = rows(vec![approving("a"), idle("b"), idle("c"), idle("d")]);
        pin(&mut state, s("a"));
        notices(
            &mut state,
            vec![
                notice("n-1", "b", NoticeKind::Input),
                notice("n-2", "c", NoticeKind::Approval),
                notice("n-3", "d", NoticeKind::Completed),
            ],
        );
        assert_eq!(state.waiting_count(), 3);
        assert_eq!(
            state.waiting_sample(2),
            [
                (Provider::Claude, "a".to_owned(), WaitKind::Approval),
                (Provider::Claude, "b".to_owned(), WaitKind::Answer)
            ]
        );
    }

    #[test]
    fn waiting_count_matches_what_mission_control_shows() {
        let (mut state, _dir) = rows(vec![
            approving("a"),
            unread("b"),
            idle("c"),
            idle("d"),
            idle("e"),
        ]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        let mut newer = notice("n-3", "d", NoticeKind::Completed);
        newer.at_ms = 2_000;
        notices(
            &mut state,
            vec![
                notice("n-1", "c", NoticeKind::Input),
                notice("n-2", "d", NoticeKind::Approval),
                newer,
                notice("n-4", "e", NoticeKind::Approval),
                notice("n-5", "a", NoticeKind::Approval),
            ],
        );
        let panes = state
            .mission_cards()
            .into_iter()
            .flat_map(|card| card.panes)
            .filter(|pane| pane.tone == PaneTone::Waiting)
            .count();
        let outside = state.mission_outside().iter().filter(|i| i.waiting).count();
        assert_eq!((panes, outside), (1, 2));
        assert_eq!(state.waiting_count(), panes + outside);
    }

    #[test]
    fn the_agents_last_line_drops_its_markdown_marks() {
        let (mut state, _dir) = rows(vec![idle("a")]);
        pin(&mut state, s("a"));
        let reply = "Done: **all** green.\n\n## Notes\n- [x] `cargo test`\n\n```sh\nls\n```";
        let mut detail = f::conversation(
            &address("a"),
            vec![
                f::user("# keep my hash"),
                f::said(MessageRole::Assistant, reply),
            ],
        );
        detail.transcript.activities = vec![];
        give(
            &mut state,
            key(&address("a"), SessionResource::Conversation),
            ClientReplyPayload::Conversation(Box::new(detail)),
        );
        let last = state.mission_cards()[0].panes[0].last.clone();
        assert_eq!(last, "Done: all green. Notes cargo test");
    }

    #[test]
    fn the_last_line_is_the_sessions_last_message_text() {
        let (mut state, _dir) = rows(vec![idle("a")]);
        pin(&mut state, s("a"));
        let last = |state: &State| state.mission_cards()[0].panes[0].last.clone();
        assert_eq!(last(&state), "");
        let conversation = |messages, activities| {
            let mut detail = f::conversation(&address("a"), messages);
            detail.transcript.activities = activities;
            ClientReplyPayload::Conversation(Box::new(detail))
        };
        let key = key(&address("a"), SessionResource::Conversation);
        give(
            &mut state,
            key.clone(),
            conversation(vec![f::user("fix\n  the bug")], vec![]),
        );
        assert_eq!(last(&state), "fix the bug");
        give(
            &mut state,
            key.clone(),
            conversation(
                vec![f::user("fix it"), f::said(MessageRole::Assistant, "Done.")],
                vec![],
            ),
        );
        assert_eq!(last(&state), "Done.");
        let mut work = f::work(2, vec![ActivityKind::Unknown]);
        work.steps[0].summary = "Edited parser.rs".into();
        give(
            &mut state,
            key,
            conversation(
                vec![f::user("fix it"), f::said(MessageRole::Assistant, "On it")],
                vec![work],
            ),
        );
        assert_eq!(last(&state), "Edited parser.rs");
    }

    fn located(id: &str, session: &str, kind: NoticeKind, at: NoticeLocation) -> AttentionNotice {
        f::notice(id, &address(session), kind, at)
    }

    #[test]
    fn toggling_opens_and_closes_and_escape_closes() {
        let (mut state, _dir) = rows(vec![idle("a")]);
        state.usage_open = true;
        state.apply(Action::OpenSearch(Default::default()));
        assert!(state.quick_open.is_some());
        state.apply(Action::ToggleMission);
        assert!(state.mission.is_some());
        assert!(state.quick_open.is_none());
        assert!(!state.usage_open);
        state.apply(Action::ToggleMission);
        assert!(state.mission.is_none());
        state.apply(Action::ToggleMission);
        state.apply(Action::CloseMission);
        assert!(state.mission.is_none());
        state.settings_open = true;
        state.apply(Action::ToggleMission);
        assert!(state.mission.is_none());
    }

    #[test]
    fn stepping_wraps_through_panes_then_outside() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b"), idle("c")]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        notices(&mut state, vec![notice("n-1", "c", NoticeKind::Input)]);
        assert_eq!(
            state.mission_items(),
            [
                MissionTarget::Pane(s("a")),
                MissionTarget::Pane(s("b")),
                MissionTarget::Outside(f::host(), "n-1".into()),
            ]
        );
        state.apply(Action::ToggleMission);
        let at = |state: &State| state.mission_index();
        let start = at(&state);
        for expected in [start + 1, start + 2].map(|i| i % 3) {
            state.apply(Action::MissionStep(1));
            assert_eq!(at(&state), expected);
        }
        state.apply(Action::MissionStep(1));
        assert_eq!(at(&state), start);
        state.apply(Action::MissionStep(-1));
        assert_eq!(at(&state), (start + 2) % 3);
    }

    #[test]
    fn stepping_an_empty_list_does_nothing() {
        let (mut state, _dir) = rows(vec![]);
        state.apply(Action::ToggleMission);
        state.apply(Action::MissionStep(1));
        assert_eq!(state.mission_index(), 0);
        assert!(state.mission_items().is_empty());
    }

    #[test]
    fn the_picked_item_stays_valid_as_the_list_changes() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b")]);
        pin(&mut state, s("a"));
        notices(&mut state, vec![notice("n-1", "b", NoticeKind::Input)]);
        state.apply(Action::ToggleMission);
        state.apply(Action::MissionStep(-1));
        assert_eq!(state.mission_items().len(), 2);
        assert_eq!(state.mission_index(), 1);
        notices(&mut state, vec![]);
        assert_eq!(state.mission_items().len(), 1);
        assert_eq!(state.mission_index(), 0);
        state.apply(Action::CloseTab(s("a")));
        assert_eq!(state.mission_index(), 0);
    }

    #[test]
    fn opening_a_pane_shows_its_tab_and_selects_it() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b"), idle("c")]);
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        pin(&mut state, s("c"));
        state.apply(Action::ToggleMission);
        state.apply(Action::MissionOpen(MissionTarget::Pane(s("b"))));
        assert!(state.mission.is_none());
        assert_eq!(state.chat.selection, Some(s("b")));
        assert_eq!(state.active_tab(), Some(s("a")));
    }

    #[test]
    fn opening_an_outside_meerkat_session_makes_a_new_tab() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b")]);
        pin(&mut state, s("a"));
        notices(
            &mut state,
            vec![located(
                "n-1",
                "b",
                NoticeKind::Input,
                NoticeLocation::Meerkat,
            )],
        );
        state.apply(Action::ToggleMission);
        state.apply(Action::MissionOpen(MissionTarget::Outside(
            f::host(),
            "n-1".into(),
        )));
        assert!(state.mission.is_none());
        assert_eq!(state.chat.selection, Some(s("b")));
        assert!(state.tab_of(&s("b")).is_some());
        assert_eq!(state.active_tab(), Some(s("b")));
    }

    #[test]
    fn external_app_notice_stays_visible_without_navigation() {
        let (mut state, _dir) = rows(vec![idle("a"), idle("b")]);
        pin(&mut state, s("a"));
        notices(
            &mut state,
            vec![located(
                "n-1",
                "b",
                NoticeKind::Input,
                NoticeLocation::CodexApp,
            )],
        );
        state.apply(Action::ToggleMission);
        state.take_worker_commands();
        state.apply(Action::MissionOpen(MissionTarget::Outside(
            f::host(),
            "n-1".into(),
        )));
        assert!(state.mission.is_some());
        assert!(f::operations(&mut state).is_empty());
        assert_eq!(state.chat.selection.as_ref(), Some(&s("a")));
        assert!(state.tab_of(&s("b")).is_none());
    }

    fn wezterm() -> NoticeLocation {
        NoticeLocation::WezTerm {
            pane: 3,
            window: Some(1),
            tab: Some(2),
        }
    }

    #[test]
    fn only_what_this_machine_can_go_to_is_reachable() {
        let ids = ["e", "f", "g", "h", "i", "j"];
        let (mut state, _dir) = rows(ids.map(idle).to_vec());
        let at = [
            NoticeLocation::Terminal,
            NoticeLocation::ClaudeDesktop,
            wezterm(),
            NoticeLocation::CodexApp,
            NoticeLocation::Meerkat,
            NoticeLocation::Unknown(7),
        ];
        let page = ids
            .iter()
            .zip(at)
            .map(|(id, at)| located(&format!("n-{id}"), id, NoticeKind::Input, at))
            .collect();
        notices(&mut state, page);
        let reachable = |id: &str| {
            state
                .mission_outside()
                .into_iter()
                .find(|item| item.notice.id == format!("n-{id}"))
                .unwrap()
                .reachable
        };
        assert!(!reachable("e"), "a plain terminal");
        assert!(!reachable("f"), "Claude desktop");
        assert!(!reachable("g"), "WezTerm");
        assert!(!reachable("h"), "the Codex app");
        assert!(reachable("i"), "Meerkat");
        assert!(!reachable("j"), "unknown source");
        // Choosing one that cannot be gone to neither handles it nor leaves.
        state.apply(Action::ToggleMission);
        state.take_worker_commands();
        state.apply(Action::MissionOpen(MissionTarget::Outside(
            f::host(),
            "n-e".into(),
        )));
        assert!(state.mission.is_some());
        assert!(f::operations(&mut state).is_empty());
    }

    #[test]
    fn dismissing_the_outside_group_handles_only_what_it_lists() {
        let (mut state, _dir) = rows(vec![approving("a"), idle("b"), idle("c"), idle("d")]);
        pin(&mut state, s("a"));
        let mut older = notice("n-2", "b", NoticeKind::Completed);
        older.at_ms = 500;
        let mut failed = notice("n-4", "d", NoticeKind::Input);
        failed.handled = true;
        notices(
            &mut state,
            vec![
                // In a tab: its pane alerts for it.
                notice("n-1", "a", NoticeKind::Approval),
                older,
                notice("n-3", "b", NoticeKind::Input),
                failed,
            ],
        );
        state.take_worker_commands();
        state.apply(Action::DismissOutside);
        let asked: Vec<_> = f::operations(&mut state)
            .into_iter()
            .filter_map(|(_, operation)| match operation {
                ClientOperation::Observe(ObservationOperation::AcknowledgeAttention {
                    ids,
                    ..
                }) => Some(ids),
                _ => None,
            })
            .collect();
        // b's older notice goes with it, or it would be listed next.
        assert_eq!(asked, [vec!["n-2".to_owned(), "n-3".to_owned()]]);
    }

    #[test]
    fn up_and_down_move_by_a_row_of_cards_then_to_the_group_below() {
        // Cards a|b, c, d, e, two to a row: [a|b] c / d e; then f and g in no tab.
        let ids = ["a", "b", "c", "d", "e", "f", "g"];
        let (mut state, _dir) = rows(ids.map(idle).to_vec());
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        for id in ["c", "d", "e"] {
            pin(&mut state, s(id));
        }
        notices(
            &mut state,
            vec![
                notice("n-1", "f", NoticeKind::Input),
                notice("n-2", "g", NoticeKind::Input),
            ],
        );
        let pick = |state: &State| state.mission_items()[state.mission_index()].clone();
        let pane = |id: &str| MissionTarget::Pane(s(id));
        state.apply(Action::ToggleMission);
        assert_eq!(pick(&state), pane("e"));
        let row = |state: &mut State, delta: i32| {
            state.apply(Action::MissionRow { delta, columns: 2 });
        };
        row(&mut state, -1);
        assert_eq!(pick(&state), pane("c"));
        row(&mut state, -1);
        assert_eq!(pick(&state), pane("c"), "the top row stays");
        state.apply(Action::MissionStep(-1));
        assert_eq!(pick(&state), pane("b"));
        row(&mut state, 1);
        assert_eq!(pick(&state), pane("d"), "a's card's column");
        row(&mut state, 1);
        assert_eq!(
            pick(&state),
            MissionTarget::Outside(f::host(), "n-1".into())
        );
        row(&mut state, 1);
        assert_eq!(
            pick(&state),
            MissionTarget::Outside(f::host(), "n-1".into()),
            "one row below"
        );
        row(&mut state, -1);
        assert_eq!(pick(&state), pane("d"), "back to the last row");
        // Three to a row: [a|b] c d / e; down from c's column clamps to the last card.
        state.apply(Action::MissionStep(-1));
        assert_eq!(pick(&state), pane("c"));
        state.apply(Action::MissionRow {
            delta: 1,
            columns: 3,
        });
        assert_eq!(pick(&state), pane("e"));
    }
}
