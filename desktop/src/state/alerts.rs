//! Alerts on the panes on screen: a session shown in a pane of the tab shown that starts
//! waiting on the user, fails or finishes a turn flashes its pane instead of raising a
//! card at the top of the window. Keyed by pane; not persisted.

use super::{Selection, State};
use meerkat_protocol::view::{AttentionNotice, HostId, NoticeKind};
use std::time::{Duration, Instant};

/// How long a finished turn's alert lasts.
pub const FINISH: Duration = Duration::from_millis(2600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    /// Waits on the user: an approval or an answer.
    Wait,
    /// Ran its turn through; only told, it goes by itself.
    Finish,
    Fail,
}

impl AlertKind {
    /// What a notice of `kind` alerts as; one of a kind not known here only tells.
    pub fn of(kind: &NoticeKind) -> Self {
        match kind {
            NoticeKind::Approval | NoticeKind::Input => Self::Wait,
            NoticeKind::Completed | NoticeKind::Unknown(_) => Self::Finish,
            NoticeKind::Failed => Self::Fail,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneAlert {
    pub kind: AlertKind,
    /// The notice that raised it, by Host and ID.
    pub notice: (HostId, String),
    /// Raised anew each time; a repeat on the same pane takes a later number.
    pub seq: u64,
    pub started: Instant,
}

impl State {
    /// Whether `pane` is seen: the main window shows the conversations (not Settings, nor
    /// Mission Control over them) and `pane` is in the tab shown.
    #[cfg(any(test, feature = "diagnostics"))]
    pub fn on_screen(&self, pane: &Selection) -> bool {
        self.screen_panes().contains(pane)
    }

    /// The panes seen, by [`on_screen`](Self::on_screen); none while the window is hidden.
    pub(super) fn screen_panes(&self) -> Vec<Selection> {
        if !(self.chat_open && self.main_window_visible)
            || self.settings_open
            || self.mission.is_some()
            || self.active_project_files().is_some()
        {
            return Vec::new();
        }
        self.tab_panes()
    }

    /// The panes of the tab shown, seen or not.
    fn tab_panes(&self) -> Vec<Selection> {
        self.active_tab()
            .map(|tab| self.panes_of(&tab))
            .unwrap_or_default()
    }

    /// Flashes the pane of `notice`'s session for it; one alerting already starts over.
    pub(super) fn raise_alert(&mut self, host: &HostId, notice: &AttentionNotice, now: Instant) {
        self.alert_seq += 1;
        self.pane_alerts.insert(
            Selection::session(host, &notice.session),
            PaneAlert {
                kind: AlertKind::of(&notice.kind),
                notice: (host.clone(), notice.id.clone()),
                seq: self.alert_seq,
                started: now,
            },
        );
    }

    /// Drops the waits of `host` that are over: their notice is handled (answered here or
    /// elsewhere) or gone from its `notices`. Failures stay: opening the session handles
    /// them on the Host, and the pane on screen is open.
    pub(super) fn drop_answered_waits(&mut self, host: &HostId, notices: &[AttentionNotice]) {
        self.pane_alerts.retain(|_, alert| {
            alert.kind != AlertKind::Wait
                || alert.notice.0 != *host
                || notices.iter().any(|n| n.id == alert.notice.1 && !n.handled)
        });
    }

    /// Drops finished turns' alerts once [`FINISH`] has passed; the others stay until
    /// cleared.
    pub fn expire_alerts(&mut self, now: Instant) {
        self.pane_alerts.retain(|_, alert| {
            alert.kind != AlertKind::Finish || now.saturating_duration_since(alert.started) < FINISH
        });
    }

    /// Drops the alerts of panes no longer in the tab shown: closed, taken out, or their tab
    /// left. Hiding the window, Settings or Mission Control keeps them.
    pub(super) fn sync_alerts(&mut self, now: Instant) {
        if !self.pane_alerts.is_empty() {
            let panes = self.tab_panes();
            self.pane_alerts.retain(|pane, _| panes.contains(pane));
        }
        self.expire_alerts(now);
    }

    /// Draft pane `draft` became `session`'s: so does its alert.
    pub(super) fn rekey_alert(&mut self, draft: &Selection, session: &Selection) {
        if let Some(alert) = self.pane_alerts.remove(draft) {
            self.pane_alerts.insert(session.clone(), alert);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{self as f, address, answer, give, operations};
    use super::*;
    use crate::state::Side;
    use crate::tray::Action;
    use meerkat_protocol::view::{
        AttentionNotice, ClientReplyPayload, GlobalResource, NoticeLocation, ResourceKey,
    };

    fn s(id: &str) -> Selection {
        Selection::session(&f::host(), &address(id))
    }

    /// The main window shows sessions a, b, c and d, none of them noticed yet.
    fn window() -> (State, tempfile::TempDir) {
        let rows = ["a", "b", "c", "d"]
            .into_iter()
            .map(|id| f::summary(&address(id), id))
            .collect();
        let (mut state, dir) = f::listing(rows, vec![f::project("/p/app", "app")]);
        state.take_worker_commands();
        state.main_window_visible = true;
        notices(&mut state, &[]);
        (state, dir)
    }

    fn pin(state: &mut State, tab: Selection) {
        state.apply(Action::Select(tab));
        state.apply(Action::PinTab);
    }

    fn split(state: &mut State, pane: Selection) {
        state.apply(Action::SplitPane {
            pane,
            side: Side::Right,
        });
    }

    /// The Host's attention page now holds `notices`, as (id, session, kind).
    fn notices(state: &mut State, notices: &[(&str, &str, NoticeKind)]) {
        let notices: Vec<AttentionNotice> = notices
            .iter()
            .map(|(id, session, kind)| {
                f::notice(id, &address(session), *kind, NoticeLocation::Meerkat)
            })
            .collect();
        give(
            state,
            ResourceKey::Global(GlobalResource::Attention),
            ClientReplyPayload::Attention(Box::new(f::attention(1, notices))),
        );
        state.sync_toasts();
    }

    fn toasted(state: &State, id: &str) -> bool {
        state.toasts.items.iter().any(|t| t.notice.id == id)
    }

    fn kind(state: &State, pane: &str) -> Option<AlertKind> {
        state.pane_alerts.get(&s(pane)).map(|alert| alert.kind)
    }

    #[test]
    fn an_alert_only_for_panes_on_screen() {
        let (mut state, _dir) = window();
        pin(&mut state, s("d"));
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        // In another tab: a card.
        let mut page = vec![("1", "d", NoticeKind::Approval)];
        notices(&mut state, &page);
        assert!(toasted(&state, "1"));
        assert_eq!(kind(&state, "d"), None);
        // Settings shown: a card.
        state.settings_open = true;
        page.insert(0, ("2", "a", NoticeKind::Input));
        notices(&mut state, &page);
        assert!(toasted(&state, "2"));
        assert_eq!(kind(&state, "a"), None);
        state.settings_open = false;
        // Window hidden: no alert (nor a card, which shows only in the window).
        state.main_window_visible = false;
        page.insert(0, ("3", "a", NoticeKind::Failed));
        notices(&mut state, &page);
        assert_eq!(kind(&state, "a"), None);
        assert!(state.toasts.items.is_empty());
        state.main_window_visible = true;
        // A pane of the tab shown, selected or not: an alert, no card.
        page.insert(0, ("4", "b", NoticeKind::Approval));
        page.insert(0, ("5", "a", NoticeKind::Failed));
        notices(&mut state, &page);
        assert_eq!(kind(&state, "b"), Some(AlertKind::Wait));
        assert_eq!(kind(&state, "a"), Some(AlertKind::Fail));
        assert!(state.toasts.items.is_empty());
    }

    #[test]
    fn wait_and_fail_stay_until_cleared_and_finish_expires_after_2_6s() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        split(&mut state, s("c"));
        notices(
            &mut state,
            &[
                ("3", "c", NoticeKind::Completed),
                ("2", "b", NoticeKind::Failed),
                ("1", "a", NoticeKind::Approval),
            ],
        );
        assert_eq!(kind(&state, "a"), Some(AlertKind::Wait));
        assert_eq!(kind(&state, "b"), Some(AlertKind::Fail));
        assert_eq!(kind(&state, "c"), Some(AlertKind::Finish));
        let started = state.pane_alerts[&s("c")].started;
        state.expire_alerts(started + FINISH - Duration::from_millis(1));
        assert_eq!(kind(&state, "c"), Some(AlertKind::Finish));
        state.expire_alerts(started + FINISH);
        assert_eq!(kind(&state, "c"), None);
        state.expire_alerts(started + Duration::from_secs(600));
        assert_eq!(state.pane_alerts.len(), 2);
        state.apply(Action::ClearPaneAlert(s("a")));
        assert_eq!(kind(&state, "a"), None);
        assert_eq!(kind(&state, "b"), Some(AlertKind::Fail));
    }

    #[test]
    fn a_new_notice_for_an_alerting_pane_restarts_it() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        let mut page = vec![("1", "a", NoticeKind::Completed)];
        notices(&mut state, &page);
        let first = state.pane_alerts[&s("a")].clone();
        assert_eq!(first.kind, AlertKind::Finish);
        page.insert(0, ("2", "a", NoticeKind::Approval));
        notices(&mut state, &page);
        let again = state.pane_alerts[&s("a")].clone();
        assert_eq!(again.kind, AlertKind::Wait);
        assert_eq!(again.seq, first.seq + 1);
        assert!(again.started >= first.started);
        // The same notice again raises nothing.
        notices(&mut state, &page);
        assert_eq!(state.pane_alerts[&s("a")].seq, again.seq);
    }

    #[test]
    fn closing_the_pane_clears_its_alert() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        notices(
            &mut state,
            &[
                ("2", "b", NoticeKind::Failed),
                ("1", "a", NoticeKind::Approval),
            ],
        );
        assert_eq!(state.pane_alerts.len(), 2);
        state.apply(Action::SelectPane(s("b")));
        state.apply(Action::ClosePane);
        assert_eq!(kind(&state, "b"), None);
        assert_eq!(kind(&state, "a"), Some(AlertKind::Wait));
        state.apply(Action::CloseTab(s("a")));
        assert!(state.pane_alerts.is_empty());
    }

    #[test]
    fn dragging_a_pane_to_another_tab_keeps_alerting_only_while_on_screen() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        notices(
            &mut state,
            &[
                ("2", "b", NoticeKind::Failed),
                ("1", "a", NoticeKind::Approval),
            ],
        );
        // b leaves for a tab of its own, which shows: a is no longer seen.
        state.apply(Action::PaneToTab(s("b")));
        assert_eq!(kind(&state, "b"), Some(AlertKind::Fail));
        assert_eq!(kind(&state, "a"), None);
        state.apply(Action::ShowTab(s("a")));
        assert!(state.pane_alerts.is_empty());
    }

    #[test]
    fn a_draft_sent_moves_its_alert_to_the_session() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        state.apply(Action::NewTab);
        let draft = state.chat.selection.clone().expect("the draft shown");
        assert!(matches!(draft, Selection::Draft(_)));
        let alert = PaneAlert {
            kind: AlertKind::Fail,
            notice: (f::host(), "x".into()),
            seq: 1,
            started: Instant::now(),
        };
        state.pane_alerts.insert(draft.clone(), alert);
        state.apply(Action::SetAgentDraft("start".into()));
        state.apply(Action::SendAgentMessage);
        let ticket = operations(&mut state)
            .pop()
            .expect("the session asked for")
            .0;
        answer(&mut state, ticket, f::opened(&address("new")));
        assert_eq!(state.chat.selection, Some(s("new")));
        assert!(!state.pane_alerts.contains_key(&draft));
        assert_eq!(kind(&state, "new"), Some(AlertKind::Fail));
        assert_eq!(state.pane_alerts.len(), 1);
    }

    #[test]
    fn mission_control_open_means_nothing_is_on_screen() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        let mut page = vec![("1", "a", NoticeKind::Approval)];
        notices(&mut state, &page);
        assert!(state.on_screen(&s("a")));
        state.apply(Action::ToggleMission);
        assert!(!state.on_screen(&s("a")));
        assert!(!state.on_screen(&s("b")));
        page.insert(0, ("2", "b", NoticeKind::Failed));
        notices(&mut state, &page);
        assert!(toasted(&state, "2"));
        assert_eq!(kind(&state, "b"), None);
        // What alerted before stays, for when Mission Control closes.
        assert_eq!(kind(&state, "a"), Some(AlertKind::Wait));
        state.apply(Action::CloseMission);
        assert!(state.on_screen(&s("b")));
    }

    #[test]
    fn notices_while_mission_control_shows_pop_no_cards_and_alert_on_its_close() {
        let (mut state, _dir) = window();
        pin(&mut state, s("c"));
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        state.apply(Action::ToggleMission);
        notices(
            &mut state,
            &[
                ("2", "c", NoticeKind::Input),
                ("1", "b", NoticeKind::Failed),
            ],
        );
        // Mission Control lists them already.
        assert_eq!(state.toasts.cards().count(), 0);
        state.apply(Action::CloseMission);
        state.sync_toasts();
        assert_eq!(kind(&state, "b"), Some(AlertKind::Fail));
        assert_eq!(state.toasts.cards().count(), 0, "c's stays quiet");
        // Once it is closed, cards pop again.
        notices(
            &mut state,
            &[
                ("3", "d", NoticeKind::Input),
                ("2", "c", NoticeKind::Input),
                ("1", "b", NoticeKind::Failed),
            ],
        );
        assert_eq!(
            state
                .toasts
                .cards()
                .map(|t| t.notice.id.as_str())
                .collect::<Vec<_>>(),
            ["3"]
        );
    }

    #[test]
    fn a_wait_alert_clears_when_its_notice_is_handled_elsewhere() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        split(&mut state, s("b"));
        notices(
            &mut state,
            &[
                ("2", "b", NoticeKind::Input),
                ("1", "a", NoticeKind::Approval),
            ],
        );
        assert_eq!(state.pane_alerts.len(), 2);
        // Answered on the phone: the Host marks it handled.
        let mut page: Vec<AttentionNotice> = [
            ("2", "b", NoticeKind::Input),
            ("1", "a", NoticeKind::Approval),
        ]
        .into_iter()
        .map(|(id, session, kind)| f::notice(id, &address(session), kind, NoticeLocation::Meerkat))
        .collect();
        page[1].handled = true;
        give(
            &mut state,
            ResourceKey::Global(GlobalResource::Attention),
            ClientReplyPayload::Attention(Box::new(f::attention(2, page))),
        );
        state.sync_toasts();
        assert_eq!(kind(&state, "a"), None);
        assert_eq!(kind(&state, "b"), Some(AlertKind::Wait));
        // Gone from the page altogether.
        notices(&mut state, &[]);
        assert!(state.pane_alerts.is_empty());
    }

    #[test]
    fn a_failure_stays_when_its_notice_is_handled() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        notices(&mut state, &[("1", "a", NoticeKind::Failed)]);
        notices(&mut state, &[]);
        assert_eq!(kind(&state, "a"), Some(AlertKind::Fail));
    }

    #[test]
    fn a_card_becomes_a_pane_alert_when_its_session_comes_on_screen() {
        let (mut state, _dir) = window();
        pin(&mut state, s("a"));
        pin(&mut state, s("b"));
        notices(&mut state, &[("1", "a", NoticeKind::Approval)]);
        assert!(toasted(&state, "1"));
        assert_eq!(kind(&state, "a"), None);
        state.apply(Action::ShowTab(s("a")));
        assert!(!toasted(&state, "1"));
        assert_eq!(kind(&state, "a"), Some(AlertKind::Wait));
        assert_eq!(state.pane_alerts[&s("a")].notice, (f::host(), "1".into()));
    }

    #[test]
    fn a_notice_of_an_unknown_kind_only_tells() {
        assert_eq!(
            AlertKind::of(&NoticeKind::Unknown(Default::default())),
            AlertKind::Finish
        );
    }
}
