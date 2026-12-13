//! Host business settings over the client protocol: revisioned, saved whole before they
//! count, and applied in place where they can be.

#[path = "support/client.rs"]
mod client;
#[path = "support/database.rs"]
mod database;

use client::{ask, failure, host, owner, settings};
use meerkat_host::application::settings::{
    SettingsModel, SettingsRevision, SettingsUpdateError, Versioned,
};
use meerkat_protocol::view::{
    ClientOperation, ClientReplyPayload, HostSettingsPatch, SettingsUpdateOutcome,
};

fn hide_imports(expected_revision: u64, hide: bool) -> ClientOperation {
    ClientOperation::UpdateSettings {
        expected_revision,
        patch: HostSettingsPatch {
            hide_claude_imports: Some(hide),
            ..Default::default()
        },
    }
}

fn outcome(payload: ClientReplyPayload) -> SettingsUpdateOutcome {
    match payload {
        ClientReplyPayload::SettingsUpdate(outcome) => *outcome,
        other => panic!("not a settings update: {other:?}"),
    }
}

#[test]
fn hot_update_applies_without_new_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    let before = settings(&client);
    assert!(!before.effective.hide_claude_imports);
    let reply = ask(&client, "hide", hide_imports(before.revision, true));
    let epoch = reply.identity.epoch.clone();
    assert_eq!(
        outcome(reply.payload),
        SettingsUpdateOutcome::Applied {
            revision: before.revision + 1
        }
    );
    let after = settings(&client);
    assert!(after.effective.hide_claude_imports);
    assert_eq!(after.pending, None, "nothing waits for a restart");
    assert_eq!(after.revision, before.revision + 1);
    let saved = meerkat_host::HostSettings::load(&dir.path().join("config")).unwrap();
    assert!(saved.codex.hide_claude_imports);
    assert_eq!(
        client::epoch(&client),
        epoch,
        "a hot update is not a restart"
    );
}

#[test]
fn concurrent_updates_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let (a, b) = (owner(&host), owner(&host));
    let read = settings(&a).revision;
    assert_eq!(settings(&b).revision, read);
    assert!(matches!(
        outcome(ask(&a, "a", hide_imports(read, true)).payload),
        SettingsUpdateOutcome::Applied { .. }
    ));
    // B read the same revision: its write would overwrite A's unseen change.
    let reply = ask(&b, "b", hide_imports(read, false));
    assert_eq!(failure(&reply.payload), "revision_conflict");
    assert!(
        settings(&b).effective.hide_claude_imports,
        "A's change holds"
    );
}

#[test]
fn save_failure_keeps_old_effective_settings() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    let client = owner(&host);
    let before = settings(&client);
    database::reject_settings_writes(&dir.path().join("config"));
    let reply = ask(&client, "hide", hide_imports(before.revision, true));
    assert_eq!(failure(&reply.payload), "settings_save_failed");
    let after = settings(&client);
    assert_eq!(after.effective, before.effective, "nothing applied unsaved");
    assert_eq!(after.revision, before.revision);
    assert!(after.error.is_some(), "the save error is shown");
}

/// A model with a field only a restart applies, standing in for future Host settings
/// that cannot change while running; today's Host settings all apply in place.
#[derive(Clone, Debug, PartialEq)]
struct Fixture {
    greeting: String,
    port: u16,
}

impl SettingsModel for Fixture {
    fn restart_only(&self, next: &Self) -> Vec<String> {
        if self.port == next.port {
            Vec::new()
        } else {
            vec!["port".into()]
        }
    }

    fn with_hot(&self, next: &Self) -> Self {
        Self {
            greeting: next.greeting.clone(),
            port: self.port,
        }
    }
}

#[test]
fn restart_required_keeps_effective_value_until_restart() {
    let mut settings = Versioned::new(
        SettingsRevision(1),
        Fixture {
            greeting: "hi".into(),
            port: 1000,
        },
    );
    let mut saved = None;
    let outcome = settings
        .update(
            SettingsRevision(1),
            |next| {
                next.greeting = "hello".into();
                next.port = 2000;
                Ok(())
            },
            |next| {
                saved = Some(next.clone());
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        outcome,
        SettingsUpdateOutcome::RestartRequired {
            revision: 2,
            fields: vec!["port".into()],
        }
    );
    // The hot field applies now; the restart-only one keeps running as it was.
    assert_eq!(
        settings.effective(),
        &Fixture {
            greeting: "hello".into(),
            port: 1000
        }
    );
    assert_eq!(settings.pending().map(|p| p.port), Some(2000));
    assert_eq!(saved.as_ref().map(|s| s.port), Some(2000), "saved as asked");

    // A failed save changes nothing, a stale revision is refused.
    let failed = settings.update(
        SettingsRevision(2),
        |next| {
            next.greeting = "lost".into();
            Ok(())
        },
        |_| Err("disk full".into()),
    );
    assert_eq!(
        failed,
        Err(SettingsUpdateError::SaveFailed("disk full".into()))
    );
    assert_eq!(settings.effective().greeting, "hello");
    assert_eq!(settings.revision(), SettingsRevision(2));
    assert_eq!(
        settings.update(SettingsRevision(1), |_| Ok(()), |_| Ok(())),
        Err(SettingsUpdateError::Conflict {
            current: SettingsRevision(2)
        })
    );

    // Restarting takes what was saved.
    settings.restart();
    assert_eq!(settings.effective().port, 2000);
    assert_eq!(settings.pending(), None);
}

#[test]
fn reverting_a_pending_change_applies_again() {
    let mut settings = Versioned::new(
        SettingsRevision(1),
        Fixture {
            greeting: "hi".into(),
            port: 1000,
        },
    );
    settings
        .update(
            SettingsRevision(1),
            |next| {
                next.port = 2000;
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
    let outcome = settings
        .update(
            SettingsRevision(2),
            |next| {
                next.port = 1000;
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(outcome, SettingsUpdateOutcome::Applied { revision: 3 });
    assert_eq!(settings.pending(), None);
}
