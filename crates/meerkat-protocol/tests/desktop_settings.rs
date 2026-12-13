use meerkat_protocol::view::{
    HostSettings, HostSettingsPatch, HostSettingsSnapshot, Provider, SettingsUpdateOutcome,
};
use meerkat_protocol::{decode_frame, encode_frame, v1 as pb};
use prost::Message;
use std::collections::BTreeMap;

#[test]
fn settings_projection_preserves_effective_and_pending_values_separately() {
    let effective = HostSettings {
        peer_connectivity: None,
        default_provider: Provider::Claude,
        runtime_paths: BTreeMap::from([
            (Provider::Claude, Some("/opt/claude".into())),
            (Provider::Codex, None),
        ]),
        remote_enabled: true,
        hide_claude_imports: false,
    };
    let mut pending = effective.clone();
    pending.remote_enabled = false;
    let snapshot = HostSettingsSnapshot {
        revision: 7,
        effective,
        pending: Some(pending),
        error: None,
    };
    let wire = pb::HostSettingsSnapshot::from(snapshot.clone());
    let encoded = encode_frame(&wire);
    let decoded =
        pb::HostSettingsSnapshot::decode(decode_frame(&encoded).unwrap().as_slice()).unwrap();
    assert_eq!(HostSettingsSnapshot::try_from(decoded).unwrap(), snapshot);
}

#[test]
fn duplicate_runtime_entries_and_missing_effective_settings_are_refused() {
    let runtime = pb::RuntimePath {
        provider: pb::Provider::Codex as i32,
        path: None,
    };
    assert!(
        HostSettings::try_from(pb::HostSettings {
            default_provider: pb::Provider::Claude as i32,
            runtime_paths: vec![runtime.clone(), runtime],
            ..Default::default()
        })
        .is_err()
    );
    assert!(HostSettingsSnapshot::try_from(pb::HostSettingsSnapshot::default()).is_err());
}

#[test]
fn clearing_runtime_override_is_not_an_absent_patch() {
    let patch = HostSettingsPatch {
        runtime_paths: BTreeMap::from([(Provider::Codex, None)]),
        ..Default::default()
    };
    let wire = pb::HostSettingsPatch::from(patch.clone());
    assert_eq!(wire.runtime_paths.len(), 1);
    assert_eq!(wire.runtime_paths[0].provider, pb::Provider::Codex as i32);
    assert_eq!(wire.runtime_paths[0].path, None);
    assert_eq!(HostSettingsPatch::try_from(wire).unwrap(), patch);
    assert!(HostSettingsPatch::try_from(pb::HostSettingsPatch::default()).is_err());
}

#[test]
fn unknown_provider_or_false_empty_runtime_override_is_refused() {
    for provider in [0, 999] {
        assert!(
            HostSettingsPatch::try_from(pb::HostSettingsPatch {
                default_provider: Some(provider),
                ..Default::default()
            })
            .is_err()
        );
    }
    assert!(
        HostSettingsPatch::try_from(pb::HostSettingsPatch {
            runtime_paths: vec![pb::RuntimePath {
                provider: pb::Provider::Codex as i32,
                path: Some(" ".into())
            }],
            ..Default::default()
        })
        .is_err()
    );
}

#[test]
fn settings_result_cannot_confuse_saved_with_applied() {
    let applied = SettingsUpdateOutcome::try_from(pb::SettingsUpdateResult {
        revision: 8,
        disposition: pb::SettingsDisposition::Applied as i32,
        pending_fields: vec![],
    })
    .unwrap();
    assert!(matches!(
        applied,
        SettingsUpdateOutcome::Applied { revision: 8 }
    ));
    let pending = SettingsUpdateOutcome::try_from(pb::SettingsUpdateResult {
        revision: 9,
        disposition: pb::SettingsDisposition::RestartRequired as i32,
        pending_fields: vec!["remote.enabled".into()],
    })
    .unwrap();
    assert!(matches!(
        pending,
        SettingsUpdateOutcome::RestartRequired { revision: 9, .. }
    ));
    for (disposition, fields) in [
        (0, vec![]),
        (999, vec![]),
        (
            pb::SettingsDisposition::Applied as i32,
            vec!["remote.enabled".into()],
        ),
        (pb::SettingsDisposition::RestartRequired as i32, vec![]),
        (
            pb::SettingsDisposition::RestartRequired as i32,
            vec!["x".into(), "x".into()],
        ),
    ] {
        assert!(
            SettingsUpdateOutcome::try_from(pb::SettingsUpdateResult {
                revision: 9,
                disposition,
                pending_fields: fields
            })
            .is_err()
        );
    }
}
