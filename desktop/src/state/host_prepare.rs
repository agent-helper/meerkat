use super::{QuitFlow, State};
use crate::host_setup::{LocalHostPolicy, LocalSetup};
use crate::hosts::LocalRelease;

impl State {
    pub(super) fn prepare_local_host_if_needed(&mut self, connected: bool) {
        if self.configuration_recovery_pending
            || !self.local_host_auto_prepare
            || self.hosts.policy() != LocalHostPolicy::Managed
        {
            return;
        }
        if connected && !self.config.local_host_prepared {
            self.config.local_host_prepared = true;
            self.save_now();
        }
        if !self.config.local_host_prepared
            && !self.local_host_prepare_attempted
            && self.quit == QuitFlow::None
            && matches!(self.hosts.local_setup, LocalSetup::NotInstalled)
        {
            self.local_host_prepare_attempted = true;
            self.hosts.prepare_bundled();
        }
    }

    pub(crate) fn local_host_preparing(&self) -> bool {
        self.local_host_prepare_attempted
            && matches!(self.hosts.local_setup, LocalSetup::NotInstalled)
            && matches!(self.hosts.release, LocalRelease::Fetching)
    }
}

#[cfg(test)]
mod tests {
    use crate::host_setup::{LocalHostPolicy, LocalSetupEvent};
    use crate::hosts::WorkerCommand;
    use crate::state::{State, settings_fixtures as fx};
    use crate::tray::Action;
    use meerkat::config::Config;
    use meerkat_presentation::language::Language;

    #[test]
    fn fresh_or_existing_preferences_without_a_prepared_host_auto_install_once() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.local_host_auto_prepare = true;
        state.start_hosts(LocalHostPolicy::Managed);
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        assert!(state.local_host_preparing());
        assert!(matches!(
            state.take_worker_commands().as_slice(),
            [WorkerCommand::AcquireHost(
                crate::host_package::Acquire::Bundled
            )]
        ));
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        assert!(state.take_worker_commands().is_empty());
    }

    #[test]
    fn a_successful_host_is_recorded_and_missing_later_requires_explicit_repair() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.local_host_auto_prepare = true;
        state.start_hosts(LocalHostPolicy::Managed);
        state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
            welcome: fx::welcome(),
            installed: false,
            started: false,
        }));
        assert!(
            Config::load(&state.config_path)
                .unwrap()
                .local_host_prepared
        );
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        assert!(state.take_worker_commands().is_empty());
    }

    #[test]
    fn remote_only_development_and_invalid_preferences_never_auto_install() {
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.start_hosts(LocalHostPolicy::Managed);
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        assert!(state.take_worker_commands().is_empty());
        state.local_host_auto_prepare = true;
        state.apply(Action::SetUseLocalHost(false));
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        assert!(state.take_worker_commands().is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"").unwrap();
        assert!(Config::load(&path).is_err());
        let mut state = State::new(
            Config::default(),
            path.clone(),
            true,
            Some("Invalid settings".into()),
        );
        assert!(!state.local_host_auto_prepare);
        state.start_hosts(LocalHostPolicy::Managed);
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        state.flush();
        assert!(state.take_worker_commands().is_empty());
        assert!(std::fs::read(path).unwrap().is_empty());
    }
    #[test]
    fn a_host_appearing_during_preparation_is_not_automatically_upgraded() {
        use crate::host_package::{HostPackage, ReleaseEvent, StagedFile, Verification};
        let (mut state, _dir) = fx::offline(Language::English, true);
        state.local_host_auto_prepare = true;
        state.start_hosts(LocalHostPolicy::Managed);
        state.apply(Action::LocalSetup(LocalSetupEvent::NotInstalled));
        state.take_worker_commands();
        state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
            welcome: fx::welcome(),
            installed: false,
            started: false,
        }));
        state.take_worker_commands();
        state.apply(Action::HostRelease(ReleaseEvent::Ready(HostPackage {
            staged: StagedFile {
                dir: "/staging/host".into(),
                executable: "/staging/host/meerkat-host".into(),
                hook: None,
                sha256: "a".repeat(64),
                verification: Verification::Bundled,
            },
            version: "0.2.0".into(),
            protocol_revision: meerkat_protocol::view::ProtocolRevision::CURRENT.0,
        })));
        assert!(
            !state
                .take_worker_commands()
                .iter()
                .any(|cmd| matches!(cmd, WorkerCommand::Setup(_)))
        );
    }
}
