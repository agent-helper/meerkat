use meerkat::config::{Config, FontSizes};

#[test]
fn invalid_settings_require_explicit_reset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let backup = dir.path().join("settings.json.backup");
    let mut config = Config {
        fps: 24,
        ..Config::default()
    };
    config.save(&path).unwrap();
    assert!(!backup.exists());

    config.fps = 18;
    config.save(&path).unwrap();
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap().fps, 18);
    assert!(!backup.exists());

    for bad in [
        b"".as_slice(),
        b"{",
        b"[]",
        br#"{"version":999}"#,
        br#"{"connectivity_schema":999}"#,
        br#"{"remote_hosts":[{"host_id":"a","device_id":"b","name":"Host"}]}"#,
    ] {
        std::fs::write(&path, bad).unwrap();
        assert!(Config::load(&path).is_err());
        assert!(config.save(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bad);
        assert_eq!(Config::reset_to_defaults(&path).unwrap(), Config::default());
        assert_eq!(Config::load(&path).unwrap(), Config::default());
    }
}

#[test]
fn missing_settings_ignore_legacy_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let backup = dir.path().join("settings.json.backup");
    std::fs::write(&backup, b"legacy backup").unwrap();

    assert_eq!(Config::load(&path).unwrap(), Config::default());
    Config::default().save(&path).unwrap();
    assert_eq!(std::fs::read(&backup).unwrap(), b"legacy backup");
}

#[test]
fn normal_save_and_reset_share_the_writer_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let original = Config {
        fps: 24,
        ..Config::default()
    };
    original.save(&path).unwrap();
    Config::default().save(&path).unwrap();
    let lock = std::fs::File::options()
        .write(true)
        .open(path.with_file_name("settings.json.write-lock"))
        .unwrap();
    lock.try_lock().unwrap();

    assert!(original.save(&path).unwrap_err().contains("lock settings"));
    assert!(
        Config::reset_to_defaults(&path)
            .unwrap_err()
            .contains("lock settings")
    );
    assert_eq!(Config::load(&path).unwrap().fps, 30);
}

#[test]
fn legacy_settings_use_font_defaults_and_custom_sizes_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(&path, "{}").unwrap();
    let mut config = Config::load(&path).unwrap();
    assert_eq!(
        config.font_sizes,
        FontSizes {
            interface: 13,
            content: 14,
            code: 12
        }
    );
    config.font_sizes = FontSizes {
        interface: 16,
        content: 19,
        code: 13,
    };
    config.save(&path).unwrap();
    assert_eq!(Config::load(&path).unwrap().font_sizes, config.font_sizes);
    config.font_sizes.code = 0;
    assert!(config.save(&path).is_err());
}
