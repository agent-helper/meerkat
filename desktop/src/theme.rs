//! Desktop palette and typography tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Gamma-space premultiplied channels; conversion preserves the existing palette rounding.
pub struct Rgba([u8; 4]);
impl Rgba {
    pub const WHITE: Self = Self::from_rgb(255, 255, 255);
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b, 255])
    }
    pub const fn from_rgba_unmultiplied_const(r: u8, g: u8, b: u8, a: u8) -> Self {
        const fn premultiply(value: u8, alpha: u8) -> u8 {
            ((value as u16 * alpha as u16 + 127) / 255) as u8
        }
        Self([premultiply(r, a), premultiply(g, a), premultiply(b, a), a])
    }
    pub const fn from_black_alpha(a: u8) -> Self {
        Self([0, 0, 0, a])
    }
    #[cfg(test)]
    pub fn r(self) -> u8 {
        self.0[0]
    }
    #[cfg(test)]
    pub fn g(self) -> u8 {
        self.0[1]
    }
    #[cfg(test)]
    pub fn b(self) -> u8 {
        self.0[2]
    }

    pub fn to_srgba_unmultiplied(self) -> [u8; 4] {
        let [r, g, b, a] = self.0;
        if a == 0 || a == 255 {
            return self.0;
        }
        let factor = 255. / f32::from(a);
        let unmultiplied = |value| (factor * f32::from(value) + 0.5) as u8;
        [unmultiplied(r), unmultiplied(g), unmultiplied(b), a]
    }
}
const fn hex(rgb: u32) -> Rgba {
    Rgba::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}
const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Rgba {
    Rgba::from_rgba_unmultiplied_const(r, g, b, a)
}

/// The resolved colors for one desktop appearance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub bg: Rgba,
    pub sidebar: Rgba,
    pub user_bubble: Rgba,
    /// The background for both message input styles.
    pub composer: Rgba,
    pub popover: Rgba,
    pub code_bg: Rgba,
    pub code_header: Rgba,
    /// Inline code's pill and text, the same teal as the iOS app's.
    pub inline_code: Rgba,
    pub inline_code_text: Rgba,
    pub code_added: Rgba,
    pub code_removed: Rgba,
    pub diff_added_bg: Rgba,
    pub diff_removed_bg: Rgba,
    pub border: Rgba,
    /// Outline of idle checkboxes, fields and buttons; stronger than `border` dividers.
    pub control_border: Rgba,
    pub text: Rgba,
    pub strong: Rgba,
    pub muted: Rgba,
    pub muted_background: Rgba,
    pub faint: Rgba,
    pub accent: Rgba,
    /// Status dots for something that works.
    pub success: Rgba,
    pub row_hover: Rgba,
    pub row_active: Rgba,
    /// Highlight for GPUI controls, including keyboard and pointer navigation in menus.
    pub control_highlight: Rgba,
    pub control_highlight_text: Rgba,
    /// Words of something that failed, and danger buttons.
    pub error: Rgba,
    /// Words of something on its way: connecting, reconnecting, waiting to be trusted.
    pub warn: Rgba,
    /// A Settings group's card.
    pub group: Rgba,
    /// Fields inside a group's card.
    pub field: Rgba,
    /// Buttons inside a group's card, and the segment chosen.
    pub button: Rgba,
    pub button_hover: Rgba,
    /// Text on an `accent` fill.
    pub on_accent: Rgba,
    /// Tab groups' colours: a Host's and a project's, by their place in their lists.
    pub groups: [Rgba; 8],
    /// Text and icons on a group's colour.
    pub on_group: Rgba,
    /// Words of what waits on the user (yellow).
    pub waiting: Rgba,
    /// The same bright orange on surfaces: the dot of what waits on the user, a waiting pane's ring,
    /// Mission Control's count; lighter than `waiting` in light mode.
    pub waiting_surface: Rgba,
    /// Text on `waiting_surface`.
    pub on_waiting_surface: Rgba,
    /// Mission Control's backdrop and the text on it.
    pub mission: Rgba,
    pub mission_text: Rgba,
    pub mission_pane: Rgba,
    /// Over what recedes behind a layer: the panes a split's side panel pops out over.
    pub scrim: Rgba,
    pub search_scrim: Rgba,
    pub glass_tint: Rgba,

    /// Tab strip selection and split count.
    pub tab_active: Rgba,
    pub tab_count: Rgba,
    pub tab_count_active: Rgba,

    /// Foreground and translucent fills over the native sidebar and title bar.
    pub glass_row_hover: Rgba,
    pub glass_row_active: Rgba,
    pub glass_border: Rgba,
    pub glass_muted: Rgba,
    pub glass_faint: Rgba,

    /// Transcript search highlights.
    pub find_match: Rgba,
    pub find_current: Rgba,

    /// Notification card indicators.
    pub notice_approval: Rgba,
    pub notice_input: Rgba,
    pub notice_completed: Rgba,
    pub notice_failed: Rgba,

    pub window_close_hover: Rgba,
    pub on_window_close: Rgba,
    pub on_error: Rgba,
    pub switch_knob: Rgba,
    pub pet_preview: Rgba,
    pub dialog_backdrop: Rgba,
    pub image_backdrop: Rgba,
    pub image_control: Rgba,
    pub image_control_hover: Rgba,
    pub on_image_control: Rgba,

    pub outline_shadow: Rgba,
    pub toast_shadow: Rgba,
    pub find_shadow: Rgba,
    pub pane_panel_shadow: Rgba,
    pub pane_drop_shadow: Rgba,
}

impl Palette {
    pub const DARK: Self = Self {
        glass_tint: hex(0xffffff),
        muted_background: hex(0x262626),
        search_scrim: Rgba::from_black_alpha(85),
        bg: hex(0x1f1f21),
        sidebar: hex(0x18181a),
        user_bubble: hex(0x2c2c30),
        composer: hex(0x2e2e32),
        popover: hex(0x28282b),
        code_bg: hex(0x19191c),
        code_header: hex(0x232327),
        inline_code: hex(0x213333),
        inline_code_text: hex(0xa8d6cf),
        code_added: hex(0x55df85),
        code_removed: hex(0xff777d),
        diff_added_bg: hex(0x173724),
        diff_removed_bg: hex(0x401f27),
        border: hex(0x303034),
        control_border: hex(0x48484d),
        text: hex(0xd2d2d5),
        strong: hex(0xf7f7f8),
        muted: hex(0xa0a0a6),
        faint: hex(0x75757b),
        accent: hex(0x6aa1ff),
        success: hex(0x30d158),
        row_hover: hex(0x242426),
        row_active: hex(0x505055),
        control_highlight: hex(0x727278),
        control_highlight_text: Rgba::WHITE,
        error: hex(0xff6961),
        warn: hex(0xffb340),
        group: hex(0x28282b),
        field: hex(0x19191c),
        button: hex(0x3a3a3e),
        button_hover: hex(0x444449),
        on_accent: hex(0xffffff),
        groups: [
            hex(0x6aa1ff),
            hex(0xb392f0),
            hex(0x4fc1c1),
            hex(0xf0a050),
            hex(0xf080b0),
            hex(0x6cc77a),
            hex(0xe0c050),
            hex(0xa0a0a6),
        ],
        on_group: hex(0x16161a),
        waiting: hex(0xffb340),
        waiting_surface: hex(0xffb340),
        on_waiting_surface: hex(0x16161a),
        mission: hex(0x0f0f11),
        mission_text: hex(0xb6b6bc),
        mission_pane: hex(0x28282b),
        scrim: Rgba::from_rgba_unmultiplied_const(0, 0, 0, 115),
        tab_active: hex(0x555860),
        tab_count: hex(0xa0a0a6),
        tab_count_active: hex(0xf7f7f8),
        glass_row_hover: rgba(255, 255, 255, 13),
        glass_row_active: rgba(255, 255, 255, 23),
        glass_border: rgba(255, 255, 255, 26),
        glass_muted: hex(0xa0a0a6),
        glass_faint: hex(0x85858b),
        find_match: rgba(255, 196, 0, 60),
        find_current: rgba(255, 150, 0, 150),
        notice_approval: hex(0xe5484d),
        notice_input: hex(0xe88a1a),
        notice_completed: hex(0x2fa46a),
        notice_failed: hex(0xd94f9b),
        window_close_hover: hex(0xc42b1c),
        on_window_close: Rgba::WHITE,
        on_error: Rgba::WHITE,
        switch_knob: Rgba::WHITE,
        pet_preview: hex(0x1e1e1e),
        dialog_backdrop: Rgba::from_black_alpha(76),
        image_backdrop: Rgba::from_black_alpha(210),
        image_control: Rgba::from_black_alpha(150),
        image_control_hover: Rgba::from_black_alpha(210),
        on_image_control: Rgba::WHITE,
        outline_shadow: Rgba::from_black_alpha(30),
        toast_shadow: Rgba::from_black_alpha(35),
        find_shadow: Rgba::from_black_alpha(36),
        pane_panel_shadow: Rgba::from_black_alpha(102),
        pane_drop_shadow: Rgba::from_black_alpha(56),
    };
    pub const LIGHT: Self = Self {
        glass_tint: hex(0x000000),
        muted_background: hex(0xf5f5f5),
        search_scrim: Rgba::from_black_alpha(85),
        bg: hex(0xffffff),
        sidebar: hex(0xf5f5f4),
        user_bubble: hex(0xefefed),
        composer: hex(0xf5f5f4),
        popover: hex(0xffffff),
        code_bg: hex(0xf6f6f4),
        code_header: hex(0xececea),
        inline_code: hex(0xe0f0ed),
        inline_code_text: hex(0x295c59),
        code_added: hex(0x087332),
        code_removed: hex(0xb72a3b),
        diff_added_bg: hex(0xd0f3da),
        diff_removed_bg: hex(0xffdce1),
        border: hex(0xe4e4e1),
        control_border: hex(0xc9c9c6),
        text: hex(0x26262a),
        strong: hex(0x0d0d10),
        muted: hex(0x6e6e74),
        faint: hex(0x9a9aa0),
        accent: hex(0x2f6fdb),
        success: hex(0x28a745),
        row_hover: hex(0xe9e9e8),
        row_active: hex(0xd8d8d8),
        control_highlight: hex(0xe9e9e8),
        control_highlight_text: hex(0x26262a),
        error: hex(0xd92d20),
        warn: hex(0xb25e00),
        group: hex(0xf7f7f6),
        field: hex(0xffffff),
        button: hex(0xffffff),
        button_hover: hex(0xf2f2f1),
        on_accent: hex(0xffffff),
        groups: [
            hex(0x2f6fdb),
            hex(0x8250df),
            hex(0x0f8b8d),
            hex(0xc4660a),
            hex(0xc2407a),
            hex(0x2e8540),
            hex(0xa8800a),
            hex(0x6b6b72),
        ],
        on_group: hex(0xffffff),
        waiting: hex(0xffb340),
        waiting_surface: hex(0xffb340),
        on_waiting_surface: hex(0x16161a),
        mission: hex(0xdeded9),
        mission_text: hex(0x4a4a50),
        mission_pane: hex(0xf6f6f6),
        scrim: Rgba::from_rgba_unmultiplied_const(20, 20, 24, 71),
        tab_active: Rgba::from_black_alpha(30),
        tab_count: hex(0x9a9aa0),
        tab_count_active: hex(0x9a9aa0),
        glass_row_hover: Rgba::from_black_alpha(12),
        glass_row_active: Rgba::from_black_alpha(30),
        glass_border: Rgba::from_black_alpha(18),
        glass_muted: hex(0x56565c),
        glass_faint: hex(0x747479),
        find_match: rgba(255, 212, 0, 90),
        find_current: rgba(255, 150, 0, 170),
        notice_approval: hex(0xe5484d),
        notice_input: hex(0xe88a1a),
        notice_completed: hex(0x2fa46a),
        notice_failed: hex(0xd94f9b),
        window_close_hover: hex(0xc42b1c),
        on_window_close: Rgba::WHITE,
        on_error: Rgba::WHITE,
        switch_knob: Rgba::WHITE,
        pet_preview: hex(0xf2f2f2),
        dialog_backdrop: Rgba::from_black_alpha(45),
        image_backdrop: Rgba::from_black_alpha(210),
        image_control: Rgba::from_black_alpha(150),
        image_control_hover: Rgba::from_black_alpha(210),
        on_image_control: Rgba::WHITE,
        outline_shadow: Rgba::from_black_alpha(30),
        toast_shadow: Rgba::from_black_alpha(35),
        find_shadow: Rgba::from_black_alpha(36),
        pane_panel_shadow: Rgba::from_black_alpha(26),
        pane_drop_shadow: Rgba::from_black_alpha(16),
    };
}

use gpui_kit::component::ThemeMode;
use meerkat::config::ThemePreferences;

pub struct BuiltinTheme {
    pub id: &'static str,
    pub name: &'static str,
    pub mode: ThemeMode,
    pub palette: Palette,
}

// The first entry in each group is its default, including for older or unknown IDs.
pub static BUILTINS: &[BuiltinTheme] = &[
    BuiltinTheme {
        id: "meerkat-light",
        name: "Meerkat Light",
        mode: ThemeMode::Light,
        palette: Palette::LIGHT,
    },
    BuiltinTheme {
        id: "meerkat-dark",
        name: "Meerkat Dark",
        mode: ThemeMode::Dark,
        palette: Palette::DARK,
    },
];

pub fn for_mode(prefs: &ThemePreferences, mode: ThemeMode) -> &'static BuiltinTheme {
    let saved = match mode {
        ThemeMode::Light => &prefs.light,
        ThemeMode::Dark => &prefs.dark,
    };
    let mut group = BUILTINS.iter().filter(|theme| theme.mode == mode);
    let default = group.next().expect("each appearance has a built-in theme");
    group
        .find(|theme| Some(theme.id) == saved.as_deref())
        .unwrap_or(default)
}

impl BuiltinTheme {
    pub fn remember(&self, prefs: &mut ThemePreferences) -> bool {
        let slot = match self.mode {
            ThemeMode::Light => &mut prefs.light,
            ThemeMode::Dark => &mut prefs.dark,
        };
        if slot.as_deref() == Some(self.id) {
            return false;
        }
        *slot = Some(self.id.into());
        true
    }
}

#[cfg(test)]
pub(crate) fn contrast(a: Rgba, b: Rgba) -> f32 {
    let luminance = |c: Rgba| {
        let channel = |v: u8| {
            let s = f32::from(v) / 255.;
            if s <= 0.039_28 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
    };
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn theme_choices_survive_reload_and_resolve_only_within_their_group() {
        use meerkat::config::Config;
        let mut config: Config = serde_json::from_str("{}").unwrap();
        let light = for_mode(&config.themes, ThemeMode::Light);
        let dark = for_mode(&config.themes, ThemeMode::Dark);
        assert_ne!(light.id, dark.id);
        assert!(dark.remember(&mut config.themes));
        assert!(light.remember(&mut config.themes));
        let mut restored: Config =
            serde_json::from_value(serde_json::to_value(config).unwrap()).unwrap();
        assert_eq!(restored.themes.dark.as_deref(), Some(dark.id));
        assert_eq!(restored.themes.light.as_deref(), Some(light.id));
        restored.themes.dark = Some(light.id.into());
        restored.themes.light = Some("removed-theme".into());
        assert_eq!(for_mode(&restored.themes, ThemeMode::Dark).id, dark.id);
        assert_eq!(for_mode(&restored.themes, ThemeMode::Light).id, light.id);
    }

    #[test]
    fn proposed_tokens_match_the_prototype() {
        let (l, d) = (Palette::LIGHT, Palette::DARK);
        assert_eq!(
            [
                l.error,
                l.warn,
                l.group,
                l.field,
                l.button,
                l.button_hover,
                l.on_accent
            ],
            [
                0xd92d20, 0xb25e00, 0xf7f7f6, 0xffffff, 0xffffff, 0xf2f2f1, 0xffffff
            ]
            .map(hex)
        );
        assert_eq!(
            [
                d.error,
                d.warn,
                d.group,
                d.field,
                d.button,
                d.button_hover,
                d.on_accent
            ],
            [
                0xff6961, 0xffb340, 0x28282b, 0x19191c, 0x3a3a3e, 0x444449, 0xffffff
            ]
            .map(hex)
        );
    }
    #[test]
    fn group_tokens_match_the_prototype() {
        let (l, d) = (Palette::LIGHT, Palette::DARK);
        assert_eq!(
            l.groups,
            [
                0x2f6fdb, 0x8250df, 0x0f8b8d, 0xc4660a, 0xc2407a, 0x2e8540, 0xa8800a, 0x6b6b72
            ]
            .map(hex)
        );
        assert_eq!(
            d.groups,
            [
                0x6aa1ff, 0xb392f0, 0x4fc1c1, 0xf0a050, 0xf080b0, 0x6cc77a, 0xe0c050, 0xa0a0a6
            ]
            .map(hex)
        );
        assert_eq!((l.on_group, d.on_group), (hex(0xffffff), hex(0x16161a)));
    }
    #[test]
    fn waiting_and_mission_tokens_match_the_prototype() {
        let (l, d) = (Palette::LIGHT, Palette::DARK);
        assert_eq!(
            [
                l.waiting,
                l.waiting_surface,
                l.on_waiting_surface,
                l.mission,
                l.mission_text
            ],
            [0xffb340, 0xffb340, 0x16161a, 0xdeded9, 0x4a4a50].map(hex)
        );
        assert_eq!(
            [
                d.waiting,
                d.waiting_surface,
                d.on_waiting_surface,
                d.mission,
                d.mission_text
            ],
            [0xffb340, 0xffb340, 0x16161a, 0x0f0f11, 0xb6b6bc].map(hex)
        );
    }
    #[test]
    fn the_scrim_matches_the_prototype() {
        // rgba(20, 20, 24, 0.28) and rgba(0, 0, 0, 0.45).
        assert_eq!(
            Palette::LIGHT.scrim,
            Rgba::from_rgba_unmultiplied_const(20, 20, 24, 71)
        );
        assert_eq!(
            Palette::DARK.scrim,
            Rgba::from_rgba_unmultiplied_const(0, 0, 0, 115)
        );
    }
    #[test]
    fn accent_links_meet_wcag_aa_contrast_in_both_themes() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            let ratio = contrast(palette.accent, palette.bg);
            assert!(
                ratio >= 4.5,
                "accent {:?} on {:?} is {ratio:.2}:1",
                palette.accent,
                palette.bg
            );
        }
    }
    #[test]
    fn composer_fill_is_distinct_and_keeps_text_readable() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            assert_ne!(palette.composer, palette.bg);
            for foreground in [palette.text, palette.muted] {
                let ratio = contrast(foreground, palette.composer);
                assert!(ratio >= 4.5, "composer text is {ratio:.2}:1");
            }
        }
    }
    #[test]
    fn dark_selection_stands_out_on_common_surfaces() {
        let palette = Palette::DARK;
        for background in [
            palette.bg,
            palette.sidebar,
            palette.group,
            palette.row_hover,
        ] {
            let ratio = contrast(palette.row_active, background);
            assert!(ratio >= 1.8, "selection on {background:?} is {ratio:.2}:1");
        }
        let ratio = contrast(palette.text, palette.row_active);
        assert!(ratio >= 4.5, "text on selection is {ratio:.2}:1");
    }
    #[test]
    fn inline_code_text_meets_wcag_aa_contrast_on_its_pill() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            let ratio = contrast(palette.inline_code_text, palette.inline_code);
            assert!(ratio >= 4.5, "inline code is {ratio:.2}:1");
        }
    }
    #[test]
    fn translucent_tokens_keep_gamma_alpha_rounding() {
        assert_eq!(
            rgba(20, 20, 24, 71).to_srgba_unmultiplied(),
            [22, 22, 25, 71]
        );
        assert_eq!(
            rgba(255, 196, 0, 60).to_srgba_unmultiplied(),
            [255, 196, 0, 60]
        );
        assert_eq!(rgba(200, 100, 30, 0).to_srgba_unmultiplied(), [0, 0, 0, 0]);
    }
}
