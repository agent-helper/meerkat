use meerkat::config::Config;
use meerkat_presentation::language::{Language, Locale};

#[test]
fn legacy_config_follows_system_and_explicit_language_overrides_it() {
    let config: Config = serde_json::from_str("{}").unwrap();
    assert_eq!(config.language, Language::Auto);
    for tag in ["zh-CN", "zh-Hant-TW", "zh_HK"] {
        assert_eq!(config.language.resolve(Some(tag)), Locale::Chinese);
        assert_eq!(Language::English.resolve(Some(tag)), Locale::English);
    }
    for tag in [Some("en-US"), Some("fr-FR"), Some("zhx"), None] {
        assert_eq!(Language::Auto.resolve(tag), Locale::English);
        assert_eq!(Language::Chinese.resolve(tag), Locale::Chinese);
    }
}

#[test]
fn language_choice_survives_atomic_config_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    for language in [Language::Chinese, Language::English, Language::Auto] {
        let config = Config {
            language,
            ..Default::default()
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().language, language);
    }
}
