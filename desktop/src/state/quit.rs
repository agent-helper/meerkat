//! Quitting the desktop. By default it only disconnects and the Host service runs on. With
//! "stop the Host when Meerkat quits" on, quitting stops this machine's Host first: at once
//! when idle, after the user's word when it is busy. Whatever the setting, a quit never cuts
//! a change to the Host short (install, update, start, stop): exiting would kill the service
//! manager's call on the worker, and an update cut off after the old Host stopped leaves
//! nothing to start the new one. The flow moves only on Actions (setup events, clicks): no
//! timer, no polling.
use super::State;
use crate::host_setup::{LocalSetup, LocalSetupAction, Pending};

/// How a quit that stops the Host stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum QuitFlow {
    #[default]
    None,
    /// The Host is being stopped; the app exits once it is.
    Stopping,
    /// The Host is busy; the user decides. `reasons` are the Host's own tokens.
    Confirm { reasons: Vec<String> },
    /// The user chose to cancel the work: the stop is asked again, cancelling it.
    ForceStopping,
    /// A change to the Host (install, update, start, stop) is under way: quit after it
    /// ends, whatever the stop-on-quit setting.
    WaitingForSetup,
}

/// The user's answer to the busy question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuitChoice {
    /// Stay: the Host and the app are left as they were.
    Cancel,
    /// Quit the app, leaving the Host running.
    LeaveHostRunning,
    /// Cancel the running work, stop the Host, then quit.
    Force,
}

impl State {
    /// The tray's Quit. `true`: exit now.
    pub(super) fn request_quit(&mut self) -> bool {
        // A quit already under way is not started again.
        if self.quit != QuitFlow::None {
            return false;
        }
        self.quit_or_wait()
    }

    /// Exits now unless a change to the Host is under way (then after it ends) or the Host
    /// is to be stopped first.
    fn quit_or_wait(&mut self) -> bool {
        if matches!(self.hosts.local_setup, LocalSetup::Working(_)) {
            self.quit = QuitFlow::WaitingForSetup;
            return false;
        }
        if !self.config.stop_local_host_on_quit {
            return true;
        }
        self.decide_quit()
    }

    /// What to do with the Host now that the user wants out and no change to it is under
    /// way, from how setup stands.
    fn decide_quit(&mut self) -> bool {
        match &self.hosts.local_setup {
            LocalSetup::Ready { .. } => {
                self.hosts.setup(LocalSetupAction::Stop {
                    cancel_running: false,
                });
                self.quit = QuitFlow::Stopping;
                false
            }
            LocalSetup::Busy { reasons, .. } => {
                let reasons = reasons.clone();
                self.ask_quit(reasons);
                false
            }
            // Nothing of the Host runs, or it is one this desktop cannot stop.
            _ => true,
        }
    }

    fn ask_quit(&mut self, reasons: Vec<String>) {
        self.quit = QuitFlow::Confirm { reasons };
        // The question is drawn in the main window: it comes up if it was closed.
        if !self.chat_open {
            self.apply_action(crate::tray::Action::OpenChat);
        }
    }

    /// Called after a setup event was applied. `true`: the Host is dealt with, exit now.
    pub(super) fn quit_after_setup(&mut self) -> bool {
        match self.quit {
            QuitFlow::None => false,
            // The Settings page answers the same Busy question too (Cancel, Force): once
            // the Host is no longer busy the question is stale.
            QuitFlow::Confirm { .. } => match &self.hosts.local_setup {
                LocalSetup::Busy { .. } => false,
                LocalSetup::Stopped => {
                    self.quit = QuitFlow::None;
                    true
                }
                LocalSetup::Working(_) => {
                    self.quit = QuitFlow::WaitingForSetup;
                    false
                }
                _ => {
                    self.quit = QuitFlow::None;
                    false
                }
            },
            // The change ended: quit as if asked now (stopping the Host only when the
            // setting says so).
            QuitFlow::WaitingForSetup => {
                if matches!(self.hosts.local_setup, LocalSetup::Working(_)) {
                    return false;
                }
                self.quit = QuitFlow::None;
                self.quit_or_wait()
            }
            QuitFlow::Stopping | QuitFlow::ForceStopping => match &self.hosts.local_setup {
                // A stray connection racing the stop is not the end: keep waiting.
                LocalSetup::Working(_) | LocalSetup::Ready { .. } => false,
                LocalSetup::Busy {
                    pending: Pending::Stop,
                    reasons,
                } => {
                    let reasons = reasons.clone();
                    self.ask_quit(reasons);
                    false
                }
                setup => {
                    if let LocalSetup::Failed(failure) = setup {
                        log::warn!("Cannot stop the Host before quitting: {failure:?}");
                    }
                    self.quit = QuitFlow::None;
                    true
                }
            },
        }
    }

    /// The answer to the busy question. `true`: exit now.
    pub(super) fn quit_choice(&mut self, choice: QuitChoice) -> bool {
        if !matches!(self.quit, QuitFlow::Confirm { .. }) {
            return false;
        }
        match choice {
            QuitChoice::Cancel => {
                self.restart_for_update = false;
                self.quit = QuitFlow::None;
                self.hosts.cancel_busy();
                false
            }
            QuitChoice::LeaveHostRunning => {
                self.quit = QuitFlow::None;
                self.hosts.cancel_busy();
                true
            }
            QuitChoice::Force => {
                self.quit = QuitFlow::ForceStopping;
                self.hosts.setup(LocalSetupAction::Stop {
                    cancel_running: true,
                });
                false
            }
        }
    }
}
