//! Quitting with and without stopping the local Host.
use super::{QuitChoice, QuitFlow, State, settings_fixtures as fx};
use crate::host_setup::{
    LocalSetup, LocalSetupAction, LocalSetupEvent, Pending, SetupFailure, SetupStep,
};
use crate::hosts::WorkerCommand;
use crate::tray::Action;
use meerkat_presentation::language::Language;

fn stop(cancel_running: bool) -> WorkerCommand {
    WorkerCommand::Setup(LocalSetupAction::Stop { cancel_running })
}

/// What was asked of the local setup (the presence and locale operations a change of the
/// Host's slot sends are not the subject here).
fn setups(state: &mut State) -> Vec<WorkerCommand> {
    state
        .take_worker_commands()
        .into_iter()
        .filter(|command| matches!(command, WorkerCommand::Setup(_)))
        .collect()
}

fn stopping_connected() -> (State, tempfile::TempDir) {
    let (mut state, dir) = fx::connected(Language::English, false);
    state.config.stop_local_host_on_quit = true;
    (state, dir)
}

fn busy(state: &mut State) {
    state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["turn_running".into()],
    }));
}

#[test]
fn quit_only_disconnects_by_default() {
    let (mut state, _dir) = fx::connected(Language::English, false);
    assert!(!state.config.stop_local_host_on_quit);
    assert!(state.apply(Action::Quit));
    assert_eq!(setups(&mut state), []);
    assert_eq!(state.quit, QuitFlow::None);
}

#[test]
fn quit_stops_an_idle_host_then_exits() {
    let (mut state, _dir) = stopping_connected();
    assert!(!state.apply(Action::Quit));
    assert_eq!(setups(&mut state), [stop(false)]);
    assert_eq!(state.quit, QuitFlow::Stopping);
    // Progress is not the end.
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Progress(
        SetupStep::Stopping
    ))));
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn busy_host_asks_and_each_choice_does_what_it_says() {
    // Cancel: stays, as it was before the quit.
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    state.take_worker_commands();
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Busy {
        pending: Pending::Stop,
        reasons: vec!["turn_running".into()],
    })));
    assert_eq!(
        state.quit,
        QuitFlow::Confirm {
            reasons: vec!["turn_running".into()]
        }
    );
    assert!(!state.apply(Action::QuitChoice(QuitChoice::Cancel)));
    assert_eq!(state.quit, QuitFlow::None);
    assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
    assert_eq!(setups(&mut state), []);

    // Leave the Host running: exits, no stop.
    state.apply(Action::Quit);
    state.take_worker_commands();
    busy(&mut state);
    assert!(state.apply(Action::QuitChoice(QuitChoice::LeaveHostRunning)));
    assert_eq!(setups(&mut state), []);

    // Force: stops cancelling, exits once stopped.
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    state.take_worker_commands();
    busy(&mut state);
    assert!(!state.apply(Action::QuitChoice(QuitChoice::Force)));
    assert_eq!(setups(&mut state), [stop(true)]);
    assert_eq!(state.quit, QuitFlow::ForceStopping);
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn the_question_brings_the_main_window_up() {
    let (mut state, _dir) = stopping_connected();
    state.chat_open = false;
    state.apply(Action::Quit);
    busy(&mut state);
    assert!(state.chat_open);
}

#[test]
fn quit_waits_for_a_running_install() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::LocalSetup(LocalSetupEvent::Progress(
        SetupStep::Installing,
    )));
    state.hosts.local_setup = LocalSetup::Working(SetupStep::Installing);
    assert!(!state.apply(Action::Quit));
    assert_eq!(state.quit, QuitFlow::WaitingForSetup);
    assert_eq!(setups(&mut state), []);
    // Still installing.
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Progress(
        SetupStep::Starting
    ))));
    // Done and running: now it stops the Host, and exits once that is done.
    let welcome = fx::welcome();
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome,
        installed: true,
        started: true,
    })));
    assert_eq!(setups(&mut state), [stop(false)]);
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn quit_waits_for_a_running_install_with_default_settings() {
    // Exiting would kill the service manager's call on the worker: an update cut short
    // leaves the old Host stopped and nothing to start the new one.
    let (mut state, _dir) = fx::connected(Language::English, false);
    assert!(!state.config.stop_local_host_on_quit);
    state.hosts.local_setup = LocalSetup::Working(SetupStep::Installing);
    assert!(!state.apply(Action::Quit));
    assert_eq!(state.quit, QuitFlow::WaitingForSetup);
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Progress(
        SetupStep::Starting
    ))));
    // Done and running: the setting is off, so the Host is left running and the app exits.
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome: fx::welcome(),
        installed: true,
        started: true,
    })));
    assert_eq!(setups(&mut state), []);
    assert_eq!(state.quit, QuitFlow::None);
}

#[test]
fn quit_waits_for_any_change_under_way_with_default_settings() {
    for step in [
        SetupStep::Connecting,
        SetupStep::Updating,
        SetupStep::Stopping,
        SetupStep::Starting,
        SetupStep::WaitingReady,
    ] {
        let (mut state, _dir) = fx::connected(Language::English, false);
        state.hosts.local_setup = LocalSetup::Working(step);
        assert!(!state.apply(Action::Quit), "{step:?}");
        assert_eq!(state.quit, QuitFlow::WaitingForSetup, "{step:?}");
        // However it ended, the app exits without asking anything of the Host.
        assert!(
            state.apply(Action::LocalSetup(LocalSetupEvent::Failed(
                SetupFailure::Upgrade("not ready".into())
            ))),
            "{step:?}"
        );
        assert_eq!(setups(&mut state), [], "{step:?}");
    }
}

#[test]
fn a_finished_install_that_left_nothing_running_just_quits() {
    let (mut state, _dir) = stopping_connected();
    state.hosts.local_setup = LocalSetup::Working(SetupStep::Installing);
    assert!(!state.apply(Action::Quit));
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn failed_stop_still_quits_and_logs() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    state.take_worker_commands();
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Failed(
        SetupFailure::Worker("no answer".into())
    ))));
}

#[test]
fn a_stopped_host_and_the_system_quit_exit_at_once() {
    let (mut state, _dir) = stopping_connected();
    assert!(state.apply(Action::SystemQuit));
    assert_eq!(setups(&mut state), []);
    state.hosts.local_setup = LocalSetup::Stopped;
    assert!(state.apply(Action::Quit));
    assert_eq!(setups(&mut state), []);
}

#[test]
fn a_second_quit_while_stopping_does_not_ask_twice() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    state.take_worker_commands();
    assert!(!state.apply(Action::Quit));
    assert_eq!(setups(&mut state), []);
}

#[test]
fn connected_during_stopping_does_not_quit() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    setups(&mut state);
    let welcome = fx::welcome();
    assert!(!state.apply(Action::LocalSetup(LocalSetupEvent::Connected {
        welcome,
        installed: false,
        started: false,
    })));
    assert_eq!(state.quit, QuitFlow::Stopping);
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn settings_force_while_asked_quits_once_stopped() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    setups(&mut state);
    busy(&mut state);
    assert!(!state.apply(Action::ForceHostBusy));
    assert_eq!(setups(&mut state), [stop(true)]);
    assert!(!matches!(state.quit, QuitFlow::Confirm { .. }));
    assert!(state.apply(Action::LocalSetup(LocalSetupEvent::Stopped)));
}

#[test]
fn settings_cancel_while_asked_drops_the_quit() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::Quit);
    setups(&mut state);
    busy(&mut state);
    assert!(!state.apply(Action::CancelHostBusy));
    assert_eq!(state.quit, QuitFlow::None);
    assert!(matches!(state.hosts.local_setup, LocalSetup::Ready { .. }));
}

#[test]
fn desktop_update_waits_for_normal_quit_and_respects_cancel() {
    let (mut state, _dir) = stopping_connected();
    state.apply(Action::DesktopUpdateReady("2.0.0".into()));
    assert!(!state.apply(Action::DesktopUpdateChoice(false)));
    assert!(!state.restart_for_update);
    assert!(setups(&mut state).is_empty());
    state.apply(Action::DesktopUpdateReady("2.1.0".into()));
    assert!(!state.apply(Action::DesktopUpdateChoice(true)));
    assert!(state.restart_for_update);
    assert_eq!(setups(&mut state), [stop(false)]);
    busy(&mut state);
    assert!(!state.apply(Action::QuitChoice(QuitChoice::Cancel)));
    assert!(!state.restart_for_update);
}
