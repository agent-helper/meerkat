use meerkat::{
    animation::{frame_at, next_wake},
    config::{Appearance, Config, Status},
};
use std::time::Duration;

#[test]
fn hidden_desktop_with_static_tray_does_not_schedule_repaints() {
    let config = Config {
        show_desktop: false,
        ..Default::default()
    };
    assert_eq!(next_wake(Duration::ZERO, &config), None);
}
#[test]
fn fully_paused_does_not_schedule_repaints() {
    let config = Config {
        animate_desktop: false,
        ..Default::default()
    };
    assert_eq!(next_wake(Duration::ZERO, &config), None);
}
#[test]
fn invisible_desktop_does_not_keep_animation_awake() {
    let config = Config {
        show_desktop: false,
        animate_desktop: true,
        ..Default::default()
    };
    assert_eq!(next_wake(Duration::ZERO, &config), None);
}
#[test]
fn frames_follow_absolute_time_and_wrap() {
    assert_eq!(frame_at(Duration::from_millis(400), 15), 6);
    assert_eq!(frame_at(Duration::from_millis(800), 15), 0);
}
#[test]
fn wake_targets_next_absolute_frame_boundary() {
    let config = Config {
        fps: 15,
        ..Default::default()
    };
    let delay = next_wake(Duration::from_millis(50), &config).unwrap();
    assert!(delay >= Duration::from_millis(16) && delay <= Duration::from_millis(17));
}
#[test]
fn settings_roundtrip_preserves_desktop_animation_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("nested/settings.json");
    let config = Config {
        animate_desktop: true,
        show_desktop: false,
        fps: 24,
        position: [321., 456.],
        status: Status::Working,
        ..Default::default()
    };
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap(), config);
}
#[test]
fn invalid_fps_and_corrupt_json_are_reported() {
    let config = Config {
        fps: 0,
        ..Default::default()
    };
    assert!(config.validate().is_err());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, "not json").unwrap();
    assert!(Config::load(&path).is_err());
}
#[test]
fn missing_settings_and_new_fields_have_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    assert_eq!(Config::load(&path).unwrap(), Config::default());
    std::fs::write(&path, r#"{"fps":24,"animate_tray":true}"#).unwrap();
    let restored = Config::load(&path).unwrap();
    assert_eq!(restored.fps, 24);
    assert!(restored.animate_desktop);
}

#[test]
fn selected_pet_animation_survives_save_and_legacy_settings_default_to_meerkat() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"desktop_animation":"Otter"}"#).unwrap();
    let config = Config::load(&path).unwrap();
    config.save(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["desktop_animation"], "Otter");
    std::fs::write(&path, "{}").unwrap();
    let legacy = serde_json::to_value(Config::load(&path).unwrap()).unwrap();
    assert_eq!(legacy["desktop_animation"], "Meerkat");
}

#[test]
fn appearance_survives_save_and_legacy_settings_follow_the_system() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"appearance":"Dark"}"#).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.appearance, Appearance::Dark);
    config.save(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["appearance"], "Dark");
    std::fs::write(&path, "{}").unwrap();
    assert_eq!(Config::load(&path).unwrap().appearance, Appearance::System);
}

#[test]
fn integration_prompts_survive_save_and_legacy_settings_ask() {
    use meerkat::config::Prompt;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"integration_prompts":{"claude":"Never"}}"#).unwrap();
    let config = Config::load(&path).unwrap();
    assert_eq!(config.integration_prompts.claude, Prompt::Never);
    assert_eq!(config.integration_prompts.codex, Prompt::Ask);
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap(), config);
    std::fs::write(&path, "{}").unwrap();
    let legacy = Config::load(&path).unwrap();
    assert_eq!(legacy.integration_prompts.claude, Prompt::Ask);
    assert_eq!(legacy.integration_prompts.codex, Prompt::Ask);
}

#[test]
fn desktop_config_keeps_unknown_fields() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{"runtime_paths": {"codex": "/custom/codex"}, "future": [1, 2]}"#,
    )
    .unwrap();
    Config::load(&path).unwrap().save(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["runtime_paths"]["codex"], "/custom/codex");
    assert_eq!(saved["future"], serde_json::json!([1, 2]));
}

fn remote_host() -> meerkat::config::RemoteHostConfig {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let peer = meerkat_client::pairing_link::PeerHostRecord::from_json(
        &fixture["publicRecord"].to_string(),
    )
    .unwrap();
    meerkat::config::RemoteHostConfig {
        host_id: peer.binding().host_id.clone(),
        name: "Studio Mac".into(),
        alias: None,
        device_id: "device-1".into(),
        disconnected: false,
        managed: None,
        managed_route_revision: 0,
        peer,
    }
}

#[test]
fn a_remote_host_saved_before_disconnecting_existed_is_connected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut saved = serde_json::to_value(Config {
        remote_hosts: vec![remote_host()],
        ..Default::default()
    })
    .unwrap();
    saved["remote_hosts"][0]
        .as_object_mut()
        .unwrap()
        .remove("disconnected");
    std::fs::write(&path, saved.to_string()).unwrap();
    assert!(!Config::load(&path).unwrap().remote_hosts[0].disconnected);
}

#[test]
fn remote_hosts_and_the_settings_host_survive_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let config = Config {
        remote_hosts: vec![remote_host()],
        use_local_host: false,
        settings_host: Some(remote_host().host_id),
        ..Default::default()
    };
    config.save(&path).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    // Connection records only: the device key lives in the Keychain.
    assert!(!saved.contains("PRIVATE") && saved.contains("device-1"));
    assert_eq!(Config::load(&path).unwrap(), config);
    let fresh = Config::default();
    assert!(fresh.use_local_host && fresh.remote_hosts.is_empty() && fresh.settings_host.is_none());
}

#[test]
fn a_remote_host_saved_twice_or_without_a_route_is_refused() {
    let twice = Config {
        remote_hosts: vec![remote_host(), remote_host()],
        ..Default::default()
    };
    assert!(twice.validate().is_err());
    let mut without_route = remote_host();
    without_route.peer.set_routes(vec![], vec![]).unwrap();
    let nowhere = Config {
        remote_hosts: vec![without_route],
        ..Default::default()
    };
    assert!(nowhere.validate().is_err());
}

#[test]
fn new_settings_default_to_launch_on_and_stop_on_quit_off() {
    assert!(Config::default().launch_local_host);
    assert!(!Config::default().stop_local_host_on_quit);
    assert!(!Config::default().show_history, "no sidebar by default");
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"use_local_host":false}"#).unwrap();
    let old = Config::load(&path).unwrap();
    assert!(old.launch_local_host && !old.stop_local_host_on_quit);
    std::fs::write(
        &path,
        r#"{"launch_local_host":false,"stop_local_host_on_quit":true}"#,
    )
    .unwrap();
    let set = Config::load(&path).unwrap();
    assert!(!set.launch_local_host && set.stop_local_host_on_quit);
}

#[test]
fn notification_settings_default_to_system_on_and_sound_off() {
    assert!(Config::default().system_notify);
    assert!(!Config::default().notify_sound);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"use_local_host":false}"#).unwrap();
    let old = Config::load(&path).unwrap();
    assert!(old.system_notify && !old.notify_sound);
    std::fs::write(&path, r#"{"system_notify":false,"notify_sound":true}"#).unwrap();
    let set = Config::load(&path).unwrap();
    assert!(!set.system_notify && set.notify_sound);
}

#[test]
fn previous_config_enables_session_restore_and_roundtrips_the_switch() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    let mut config = Config::load(&path).unwrap();
    assert!(config.restore_sessions);
    assert!(config.workspace.is_none());
    config.restore_sessions = false;
    config.save(&path).unwrap();
    assert!(!Config::load(&path).unwrap().restore_sessions);
}

#[test]
fn input_style_defaults_for_legacy_settings_and_survives_atomic_save() {
    use meerkat::config::InputStyle;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, r#"{"fps":24}"#).unwrap();
    let mut config = Config::load(&path).unwrap();
    assert_eq!(config.input_style, InputStyle::Command);
    config.input_style = InputStyle::Chat;
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap().input_style, InputStyle::Chat);
    assert_eq!(Config::load(&path).unwrap().fps, 24);
}

#[test]
fn peer_records_roundtrip_and_reject_identity_mismatch() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../proto/fixtures/connectivity/pairing.json"
    ))
    .unwrap();
    let mut value = serde_json::to_value(Config::default()).unwrap();
    value["remote_hosts"] = serde_json::json!([{
        "host_id": fixture["publicRecord"]["binding"]["hostId"],
        "name": "Peer Host", "device_id": "device-1", "peer": fixture["publicRecord"]
    }]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, value.to_string()).unwrap();
    let config = Config::load(&path).unwrap();
    config.save(&path).unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let normalized: serde_json::Value = serde_json::from_str(
        &meerkat_client::pairing_link::PeerHostRecord::from_json(
            &fixture["publicRecord"].to_string(),
        )
        .unwrap()
        .to_json()
        .unwrap(),
    )
    .unwrap();
    assert_eq!(saved["remote_hosts"][0]["peer"], normalized);
    value["remote_hosts"][0]["host_id"] = "a different host".into();
    std::fs::write(&path, value.to_string()).unwrap();
    assert!(Config::load(&path).is_err());
}
