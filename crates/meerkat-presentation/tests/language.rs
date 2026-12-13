use meerkat_presentation::language::{Language, Locale};
#[test]
fn automatic_language_resolves_primary_tag_and_explicit_choice_overrides_system() {
    for tag in ["zh-Hans", "zh_CN.UTF-8", "ZH-TW", "zh.UTF-8"] {
        assert_eq!(Language::Auto.resolve(Some(tag)), Locale::Chinese);
    }
    for tag in [None, Some("en_US"), Some("fr-FR"), Some("")] {
        assert_eq!(Language::Auto.resolve(tag), Locale::English);
    }
    assert_eq!(Language::Chinese.resolve(Some("en-US")), Locale::Chinese);
    assert_eq!(Language::English.resolve(Some("zh-CN")), Locale::English);
}
