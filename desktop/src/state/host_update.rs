use super::State;
use crate::host_package::{HostPackage, Verification};
use crate::host_setup::{LocalHostPolicy, LocalSetup, LocalSetupAction};
use crate::hosts::LocalRelease;

impl State {
    pub(super) fn offer_host_update_notice(&mut self) {
        let LocalRelease::Ready(package) = &self.hosts.release else {
            self.host_update_notice = None;
            return;
        };
        if package.staged.verification != Verification::Bundled
            || self
                .config
                .host_update_notices_seen
                .contains(&package.staged.sha256)
        {
            self.host_update_notice = None;
            return;
        }
        self.host_update_notice = Some(package.clone());
    }

    /// Only a still-staged, applicable local update may be presented or applied.
    pub(crate) fn host_update_offer(&self) -> Option<&HostPackage> {
        let package = self.host_update_notice.as_ref()?;
        if self.hosts.policy() != LocalHostPolicy::Managed
            || !matches!(
                self.hosts.local_setup,
                LocalSetup::Ready { .. } | LocalSetup::Stopped
            )
            || !matches!(&self.hosts.release, LocalRelease::Ready(current) if current == package)
            || !matches!(
                self.hosts.package_action(package),
                Some(LocalSetupAction::Upgrade { .. })
            )
        {
            return None;
        }
        Some(package)
    }

    pub(super) fn host_update_notice_shown(&mut self, hash: String) {
        if self
            .host_update_offer()
            .is_some_and(|p| p.staged.sha256 == hash)
            && !self.config.host_update_notices_seen.contains(&hash)
        {
            self.config.host_update_notices_seen.push(hash);
            self.save_now();
        }
    }

    pub(super) fn update_host_from_notice(&mut self) {
        let action = self
            .host_update_offer()
            .and_then(|p| self.hosts.package_action(p));
        self.host_update_notice = None;
        if let Some(action) = action {
            self.hosts.setup(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::host_package::{HostPackage, ReleaseEvent, StagedFile, Verification};
    use crate::host_setup::LocalSetupAction;
    use crate::hosts::{LocalRelease, WorkerCommand};
    use crate::state::{State, settings_fixtures as fx};
    use crate::tray::Action;
    use meerkat::config::Config;
    use meerkat_presentation::language::Language;

    fn offer(state: &mut State, hash: &str) {
        state.hosts.release = LocalRelease::Checking;
        state.apply(Action::HostRelease(ReleaseEvent::BundleChecked(Ok(Some(
            HostPackage {
                staged: StagedFile {
                    dir: "/staging/build".into(),
                    executable: "/staging/build/meerkat-host".into(),
                    hook: None,
                    sha256: hash.into(),
                    verification: Verification::Bundled,
                },
                version: "0.2.0".into(),
                protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
            },
        )))));
    }

    #[test]
    fn notice_is_persisted_only_when_shown_and_each_build_is_remembered() {
        let (mut state, _dir) = fx::connected(Language::English, true);
        offer(&mut state, "build-a");
        assert!(state.host_update_notice.is_some());
        assert!(state.config.host_update_notices_seen.is_empty());
        state.apply(Action::HostUpdateNoticeShown("build-a".into()));
        let loaded = Config::load(&state.config_path).unwrap();
        assert_eq!(loaded.host_update_notices_seen, ["build-a"]);
        state.apply(Action::DismissHostUpdateNotice);
        assert!(matches!(state.hosts.release, LocalRelease::Ready(_)));
        // Restored preferences suppress the same build, including after another build.
        let (mut restarted, _dir) = fx::connected(Language::English, true);
        restarted.config = loaded;
        offer(&mut restarted, "build-a");
        assert!(restarted.host_update_notice.is_none());
        offer(&mut restarted, "build-b");
        assert!(restarted.host_update_notice.is_some());
        restarted.apply(Action::HostUpdateNoticeShown("build-b".into()));
        restarted.apply(Action::DismissHostUpdateNotice);
        offer(&mut restarted, "build-a");
        assert!(restarted.host_update_notice.is_none());
    }

    #[test]
    fn updating_from_notice_uses_normal_upgrade_and_a_stale_offer_cannot_run() {
        let (mut state, _dir) = fx::connected(Language::English, true);
        state.take_worker_commands();
        offer(&mut state, "build-a");
        state.apply(Action::HostUpdateNoticeShown("build-a".into()));
        state.apply(Action::UpdateHostFromNotice);
        assert!(state.host_update_notice.is_none());
        assert!(matches!(
            state.take_worker_commands().as_slice(),
            [WorkerCommand::Setup(LocalSetupAction::Upgrade {
                cancel_running: false,
                ..
            })]
        ));
        let (mut state, _dir) = fx::connected(Language::English, true);
        state.take_worker_commands();
        offer(&mut state, "build-a");
        state.hosts.release = LocalRelease::UpToDate;
        state.apply(Action::UpdateHostFromNotice);
        assert!(state.take_worker_commands().is_empty());
    }
}
