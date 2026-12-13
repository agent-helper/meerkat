//! Loads the quota of the selected Host when its GitHub settings page opens.
use super::{
    HostTab, SettingsPage, State,
    settings::{self, Asked},
};
use crate::hosts::Ticket;
use meerkat_protocol::{
    v1::GithubStatus,
    view::{
        ClientOperation, ClientReplyPayload, Epoch, HostId, ProjectOperation, WorkspaceOperation,
        WorkspaceReply,
    },
};
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime},
};

const CACHE_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(crate) struct GithubQuotaPage {
    target: Option<(HostId, Epoch)>,
    entries: HashMap<(HostId, Epoch), QuotaEntry>,
}

#[derive(Default)]
pub(crate) struct QuotaEntry {
    requested: Option<Instant>,
    pub pending: Option<Ticket>,
    pub result: Option<Result<(GithubStatus, SystemTime), String>>,
}

impl GithubQuotaPage {
    pub fn current(&self) -> Option<&QuotaEntry> {
        self.entries.get(self.target.as_ref()?)
    }
}

impl State {
    pub(super) fn sync_github_quota(&mut self) {
        let target = (self.settings_open
            && self.host_tab() == HostTab::Github
            && matches!(&self.settings_page, SettingsPage::Host(_))
            && self.settings_online()
            && self.settings_slot().is_some_and(|s| {
                s.client.welcome.capabilities.github
                    && s.client.welcome.role == meerkat_protocol::view::DeviceRole::Owner
            }))
        .then(|| {
            self.settings_slot()
                .map(|slot| (slot.host_id.clone(), slot.client.epoch().clone()))
        })
        .flatten();
        let entering = target != self.github_quota.target;
        if entering {
            self.github_quota.target = target;
            self.github_quota.entries.retain(|(id, epoch), entry| {
                let keep = self
                    .hosts
                    .slot(id)
                    .is_some_and(|slot| slot.client.epoch() == epoch);
                if !keep && let Some(ticket) = entry.pending {
                    self.hosts.forget_operation(ticket);
                }
                keep
            });
        }
        let locale = self.locale();
        for entry in self.github_quota.entries.values_mut() {
            let Some(ticket) = entry.pending else {
                continue;
            };
            let result = match settings::asked(&self.hosts, ticket) {
                Some(Asked::Waiting) => continue,
                Some(Asked::Answered(ClientReplyPayload::Workspace(reply))) => match reply.as_ref()
                {
                    WorkspaceReply::GithubStatus(status) => Ok((status.clone(), SystemTime::now())),
                    _ => Err(locale
                        .text("Unexpected Host response", "主机返回了意外响应")
                        .into()),
                },
                Some(Asked::Failed(error)) => Err(error.message.clone()),
                Some(Asked::Error(error)) => Err(error.into()),
                Some(Asked::NotSent(reason)) => Err(format!("{reason:?}")),
                _ => Err(locale
                    .text(
                        "Request interrupted. Refresh to retry.",
                        "查询中断，请刷新重试。",
                    )
                    .into()),
            };
            entry.result = Some(result);
            entry.pending = None;
            self.hosts.forget_operation(ticket);
        }
        if entering
            && self.github_quota.target.is_some()
            && self
                .github_quota
                .current()
                .and_then(|entry| entry.requested)
                .is_none_or(|at| at.elapsed() >= CACHE_TTL)
        {
            self.refresh_github_quota();
        }
    }

    pub(super) fn refresh_github_quota(&mut self) {
        let Some(target) = &self.github_quota.target else {
            return;
        };
        let (host, epoch) = target;
        let entry = self.github_quota.entries.entry(target.clone()).or_default();
        if entry.pending.is_some() {
            return;
        }
        entry.requested = Some(Instant::now());
        let operation = ClientOperation::Projects(ProjectOperation::Workspace(
            WorkspaceOperation::GithubStatus,
        ));
        match self.hosts.submit_from(host, operation, epoch) {
            Ok(ticket) => entry.pending = Some(ticket),
            Err(reason) => entry.result = Some(Err(format!("{reason:?}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hosts::HostReply,
        state::{HostKey, multi_host_tests as fixture},
        tray::Action,
    };
    use meerkat_protocol::view::ClientReply;

    #[test]
    fn reopening_reuses_each_hosts_quota_until_expiry_or_manual_refresh() {
        let (mut state, _directory) = fixture::two_hosts(vec![]);
        state.apply(Action::Settings);
        state.apply(Action::OpenHostSection(HostKey::Local, HostTab::Github));
        let local = state.github_quota.current().unwrap().pending.unwrap();
        state.apply(Action::RefreshGithubQuota);
        assert_eq!(state.github_quota.current().unwrap().pending, Some(local));
        state.apply(Action::OpenHostSection(
            HostKey::Remote(fixture::remote()),
            HostTab::Github,
        ));
        let remote = state.github_quota.current().unwrap().pending.unwrap();
        assert_ne!(local, remote);
        let answer = |id: HostId, account: &str| {
            HostReply::Done(Ok(ClientReply {
                id: "quota".into(),
                host_now_ms: None,
                identity: fixture::identity(&id),
                payload: ClientReplyPayload::Workspace(Box::new(WorkspaceReply::GithubStatus(
                    GithubStatus {
                        account: account.into(),
                        ..Default::default()
                    },
                ))),
            }))
        };
        state.hosts.on_reply(
            &fixture::local(),
            local,
            answer(fixture::local(), "local-account"),
        );
        state.sync_github_quota();
        assert!(state.github_quota.current().unwrap().result.is_none());
        state.hosts.on_reply(
            &fixture::remote(),
            remote,
            answer(fixture::remote(), "remote-account"),
        );
        state.sync_github_quota();
        assert_eq!(
            state
                .github_quota
                .current()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .0
                .account,
            "remote-account"
        );
        state.apply(Action::OpenHostSection(HostKey::Local, HostTab::Github));
        let entry = state.github_quota.current().unwrap();
        assert!(entry.pending.is_none());
        assert_eq!(
            entry.result.as_ref().unwrap().as_ref().unwrap().0.account,
            "local-account"
        );

        state.apply(Action::OpenHostSection(HostKey::Local, HostTab::Overview));
        let entry = state
            .github_quota
            .entries
            .iter_mut()
            .find(|((id, _), _)| id == &fixture::local())
            .unwrap()
            .1;
        entry.requested = Some(Instant::now() - CACHE_TTL);
        state.apply(Action::OpenHostSection(HostKey::Local, HostTab::Github));
        assert!(state.github_quota.current().unwrap().pending.is_some());

        state.apply(Action::OpenHostSection(
            HostKey::Remote(fixture::remote()),
            HostTab::Github,
        ));
        assert!(state.github_quota.current().unwrap().pending.is_none());
        state.apply(Action::RefreshGithubQuota);
        assert!(state.github_quota.current().unwrap().pending.is_some());
    }
}
