//! Transient attention cards. Snapshots establish a baseline; only new IDs may surface.

use super::{Selection, State};
use meerkat_protocol::view::{AttentionNotice, HostId};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

pub const LIFETIME: Duration = Duration::from_secs(5);
pub const LIMIT: usize = 3;

#[derive(Debug)]
pub struct Toast {
    pub host: HostId,
    pub notice: AttentionNotice,
    pub started: Instant,
    /// Came while Mission Control showed, which lists it: kept only to alert its pane once
    /// it is on screen, never popped as a card.
    pub quiet: bool,
}

#[derive(Debug, Default)]
pub struct Toasts {
    seen: HashMap<HostId, HashSet<String>>,
    pub items: Vec<Toast>,
    /// Local operation feedback, replacing the previous message when repeated.
    pub message: Option<(String, Instant)>,
    /// New notices come as quiet cards: Mission Control shows.
    pub quiet: bool,
}

#[derive(Default)]
pub struct ReceivedNotices<'a> {
    alerts: Vec<(HostId, AttentionNotice)>,
    off_screen: Vec<&'a AttentionNotice>,
}

impl Toasts {
    /// Takes in `host`'s notices: new ones whose session is `on_screen` come back, for its
    /// pane to alert, as do cards of sessions come on screen; the other new ones become
    /// cards while the window is `visible`.
    pub fn receive<'a>(
        &mut self,
        host: &HostId,
        notices: &'a [AttentionNotice],
        visible: bool,
        on_screen: &[Selection],
        now: Instant,
    ) -> ReceivedNotices<'a> {
        let initialized = self.seen.contains_key(host);
        let seen = self.seen.entry(host.clone()).or_default();
        // Keep consumed IDs across pages without copying the lifetime's whole set on
        // every countdown frame. Handled and alerting IDs are consumed as well.
        let mut incoming: Vec<_> = notices
            .iter()
            .rev()
            .filter(|n| seen.insert(n.id.clone()))
            .filter(|n| !n.handled)
            .collect();
        self.items.retain(|t| {
            &t.host != host || notices.iter().any(|n| n.id == t.notice.id && !n.handled)
        });
        let mut received = ReceivedNotices::default();
        if initialized {
            // Pages arrive newest first; append oldest first so overflow evicts the oldest.
            incoming.sort_by_key(|n| n.at_ms);
            for notice in incoming {
                if on_screen.contains(&Selection::session(host, &notice.session)) {
                    received.alerts.push((host.clone(), notice.clone()));
                    continue;
                }
                received.off_screen.push(notice);
                if visible {
                    self.items.push(Toast {
                        host: host.clone(),
                        notice: notice.clone(),
                        started: now,
                        quiet: self.quiet,
                    });
                }
            }
            let overflow = self.items.len().saturating_sub(LIMIT);
            self.items.drain(..overflow);
        }
        received.alerts.extend(self.expire(now, visible, on_screen));
        received
    }

    /// Drops cards past their lifetime, all of them while the window is hidden; gives back
    /// the notices of the others whose session is now `on_screen`, for its pane to alert.
    pub fn expire(
        &mut self,
        now: Instant,
        visible: bool,
        on_screen: &[Selection],
    ) -> Vec<(HostId, AttentionNotice)> {
        if self.message.as_ref().is_some_and(|(_, started)| {
            !visible || now.saturating_duration_since(*started) >= LIFETIME
        }) {
            self.message = None;
        }
        let mut shown = Vec::new();
        self.items.retain(|t| {
            if !visible || now.saturating_duration_since(t.started) >= LIFETIME {
                return false;
            }
            if on_screen.contains(&Selection::session(&t.host, &t.notice.session)) {
                shown.push((t.host.clone(), t.notice.clone()));
                return false;
            }
            true
        });
        shown
    }

    /// The cards popped, quiet ones left out.
    pub fn cards(&self) -> impl Iterator<Item = &Toast> {
        self.items.iter().filter(|t| !t.quiet)
    }

    pub fn clear_attention(&mut self) {
        self.items.clear();
        self.seen.clear();
    }

    pub fn reset_host(&mut self, host: &HostId) {
        self.seen.remove(host);
        self.items.retain(|t| &t.host != host);
    }
}

impl State {
    /// Takes in the Hosts' new notices: a card each, or an alert on its pane when the
    /// session is on screen (see `alerts`).
    pub fn sync_toasts(&mut self) {
        let visible = self.chat_open && self.main_window_visible;
        let on_screen = self.screen_panes();
        self.toasts.quiet = self.mission.is_some();
        let pages: Vec<_> = self
            .hosts
            .listed()
            .filter_map(|s| {
                self.attention(&s.host_id)
                    .map(|p| (s.host_id.clone(), p.notices.clone()))
            })
            .collect();
        let now = Instant::now();
        for (host, notices) in pages {
            let received = self
                .toasts
                .receive(&host, &notices, visible, &on_screen, now);
            #[cfg(any(target_os = "macos", windows))]
            if self.config.system_notify {
                crate::system::notify_attention(
                    &host,
                    &received.off_screen,
                    self.locale(),
                    self.config.notify_sound,
                );
            }
            self.drop_answered_waits(&host, &notices);
            for (host, notice) in received.alerts {
                self.raise_alert(&host, &notice, now);
            }
        }
        for (host, notice) in self.toasts.expire(now, visible, &on_screen) {
            self.raise_alert(&host, &notice, now);
        }
        self.sync_alerts(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::fixtures::{address, host};
    fn notice(
        id: &str,
        session: meerkat_protocol::view::SessionAddress,
        kind: meerkat_protocol::view::NoticeKind,
    ) -> meerkat_protocol::view::AttentionNotice {
        crate::state::fixtures::notice(
            id,
            &session,
            kind,
            meerkat_protocol::view::NoticeLocation::Meerkat,
        )
    }
    use meerkat_protocol::view::NoticeKind;

    #[test]
    fn first_snapshot_is_baseline_and_newest_three_expire_independently() {
        let now = Instant::now();
        let mut stack = Toasts::default();
        let mut notices = vec![notice("old", address("old"), NoticeKind::Completed)];
        stack.receive(&host(), &notices, true, &[], now);
        assert!(stack.items.is_empty());
        for id in ["1", "2", "3", "4"] {
            notices.insert(0, notice(id, address(id), NoticeKind::Completed));
            stack.receive(
                &host(),
                &notices,
                true,
                &[],
                now + Duration::from_secs(id.parse().unwrap()),
            );
        }
        assert_eq!(
            stack
                .items
                .iter()
                .map(|t| t.notice.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"]
        );
        stack.expire(now + Duration::from_secs(7), true, &[]);
        assert_eq!(
            stack
                .items
                .iter()
                .map(|t| t.notice.id.as_str())
                .collect::<Vec<_>>(),
            ["3", "4"]
        );
    }

    #[test]
    fn same_timestamp_batch_evicts_oldest_and_host_ids_stay_distinct() {
        let now = Instant::now();
        let mut stack = Toasts::default();
        stack.receive(&host(), &[], true, &[], now);
        let batch: Vec<_> = ["4", "3", "2", "1"]
            .into_iter()
            .map(|id| notice(id, address(id), NoticeKind::Completed))
            .collect();
        stack.receive(&host(), &batch, true, &[], now);
        assert_eq!(
            stack
                .items
                .iter()
                .map(|t| t.notice.id.as_str())
                .collect::<Vec<_>>(),
            ["2", "3", "4"]
        );
        let remote = HostId::new("other-host").unwrap();
        stack.receive(&remote, &[], true, &[], now);
        let shown = Selection::session(&host(), &address("4"));
        let notices = [notice("4", address("4"), NoticeKind::Completed)];
        let received = stack.receive(&remote, &notices, true, std::slice::from_ref(&shown), now);
        assert_eq!(stack.items.last().unwrap().host, remote);
        // The card of this Host's 4, now on screen, turns into its pane's alert.
        assert_eq!(
            received
                .alerts
                .iter()
                .map(|(h, n)| (h.clone(), n.id.as_str()))
                .collect::<Vec<_>>(),
            [(host(), "4")]
        );
        assert!(
            stack
                .items
                .iter()
                .all(|t| t.host != host() || t.notice.id != "4")
        );
    }

    #[test]
    fn a_notice_reentering_the_snapshot_never_replays() {
        let now = Instant::now();
        let mut stack = Toasts::default();
        stack.receive(&host(), &[], true, &[], now);
        let n = notice("old", address("a"), NoticeKind::Completed);
        stack.receive(&host(), std::slice::from_ref(&n), true, &[], now);
        stack.receive(&host(), &[], true, &[], now);
        stack.receive(&host(), &[n], true, &[], now);
        assert!(stack.items.is_empty());
    }

    #[test]
    fn hidden_on_screen_handled_and_duplicate_notices_never_replay() {
        let now = Instant::now();
        let mut stack = Toasts::default();
        let baseline = [notice("old", address("old"), NoticeKind::Input)];
        assert!(
            stack
                .receive(&host(), &baseline, false, &[], now)
                .off_screen
                .is_empty()
        );
        let a = notice("a", address("a"), NoticeKind::Input);
        let first = stack.receive(&host(), std::slice::from_ref(&a), false, &[], now);
        assert_eq!(first.off_screen, [&a]);
        let duplicate = stack.receive(&host(), std::slice::from_ref(&a), true, &[], now);
        assert!(duplicate.off_screen.is_empty());
        assert!(stack.items.is_empty());
        let b = notice("b", address("b"), NoticeKind::Input);
        // On screen: its pane alerts instead of a card.
        let shown = Selection::session(&host(), &b.session);
        let mut handled = notice("handled", address("handled"), NoticeKind::Input);
        handled.handled = true;
        let notices = [a, b, handled];
        let received = stack.receive(&host(), &notices, true, std::slice::from_ref(&shown), now);
        assert!(received.off_screen.is_empty());
        assert!(stack.items.is_empty());
        assert_eq!(
            received
                .alerts
                .iter()
                .map(|(_, n)| n.id.as_str())
                .collect::<Vec<_>>(),
            ["b"]
        );
        let mut c = notice("c", address("c"), NoticeKind::Completed);
        stack.receive(&host(), std::slice::from_ref(&c), true, &[], now);
        assert_eq!(stack.items.len(), 1);
        c.handled = true;
        stack.receive(&host(), &[c], true, &[], now);
        assert!(stack.items.is_empty());
    }
}
