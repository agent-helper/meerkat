//! Syntax styles from Zed's assets/themes/one/one.json, bundled for offline use.
use gpui_kit::{
    App, Hsla, StyleRefinement, Styled,
    component::{ActiveTheme, ThemeMode, highlighter::HighlightTheme},
};
use std::sync::{Arc, LazyLock};

pub(super) fn one(mode: ThemeMode) -> Arc<HighlightTheme> {
    static LIGHT: LazyLock<Arc<HighlightTheme>> = LazyLock::new(|| {
        Arc::new(
            serde_json::from_str(include_str!("../../assets/themes/one-light.json"))
                .expect("valid bundled One Light"),
        )
    });
    static DARK: LazyLock<Arc<HighlightTheme>> = LazyLock::new(|| {
        Arc::new(
            serde_json::from_str(include_str!("../../assets/themes/one-dark.json"))
                .expect("valid bundled One Dark"),
        )
    });
    match mode {
        ThemeMode::Light => LIGHT.clone(),
        ThemeMode::Dark => DARK.clone(),
    }
}

pub(super) fn foreground(cx: &App) -> Hsla {
    cx.theme()
        .highlight_theme
        .style
        .editor_foreground
        .unwrap_or(cx.theme().foreground)
}

pub(super) fn background(cx: &App) -> Hsla {
    cx.theme()
        .highlight_theme
        .style
        .editor_background
        .unwrap_or(cx.theme().background)
}

pub(super) fn block(cx: &App) -> StyleRefinement {
    StyleRefinement::default()
        .text_size(cx.theme().mono_font_size)
        .bg(background(cx))
        .text_color(foreground(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn system_appearance_selects_the_registered_group(cx: &mut gpui_kit::TestAppContext) {
        use crate::gpui_dev::{init_test_theme, install_theme, palette};
        use gpui_kit::{Styled, WindowAppearance, div, px};
        cx.update(|cx| {
            init_test_theme(cx);
            let mut config = meerkat::config::Config::default();
            for (system, mode) in [
                (WindowAppearance::Dark, ThemeMode::Dark),
                (WindowAppearance::Light, ThemeMode::Light),
            ] {
                install_theme(&config, system, cx);
                assert_eq!(cx.theme().mode, mode);
                let rem = cx.theme().font_size;
                assert_eq!(crate::gpui_dev::content_font_size(cx), px(14.));
                assert_eq!(cx.theme().mono_font_size, px(12.));
                for (mut label, expected) in
                    [(div().text_sm(), px(13.)), (div().text_xs(), rem * 0.75)]
                {
                    assert_eq!(
                        label.text_style().font_size.unwrap().to_pixels(rem),
                        expected
                    );
                }
                assert_eq!(cx.theme().font_family.as_ref(), "Arial");
                assert_ne!(cx.theme().font_family, cx.theme().mono_font_family);
                assert_eq!(
                    palette(cx),
                    crate::theme::for_mode(&config.themes, mode).palette
                );
                assert_eq!(cx.theme().highlight_theme.appearance, mode);
            }
            config.appearance = meerkat::config::Appearance::Dark;
            install_theme(&config, WindowAppearance::Light, cx);
            assert_eq!(cx.theme().mode, ThemeMode::Dark);
            config.font_sizes = meerkat::config::FontSizes {
                interface: 21,
                content: 18,
                code: 16,
            };
            install_theme(&config, WindowAppearance::Light, cx);
            assert_eq!(cx.theme().font_size, px(24.));
            assert_eq!(crate::gpui_dev::content_font_size(cx), px(18.));
            assert_eq!(cx.theme().mono_font_size, px(16.));
        });
    }

    #[test]
    fn bundled_themes_resolve_syntax_for_both_modes() {
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            let theme = one(mode);
            assert_eq!(theme.appearance, mode);
            for name in [
                "keyword",
                "string",
                "comment",
                "comment.doc",
                "number",
                "function",
                "type",
                "string.escape",
            ] {
                assert!(
                    theme
                        .style
                        .syntax
                        .style(name)
                        .and_then(|style| style.color)
                        .is_some(),
                    "{name}"
                );
            }
        }
    }
}
