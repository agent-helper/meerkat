use image::{RgbaImage, imageops::crop_imm};
pub const SIZE: u32 = 128;
pub const TEXTURE_SIZE: u32 = 256;
const SENTRY_ATLAS: &[u8] = include_bytes!("../assets/desktop-sentry/sentry-atlas.png");
pub const CODEX_MARK: &[u8] = include_bytes!("../assets/agents/codex.png");
pub const ANTIGRAVITY_MARK: &[u8] = include_bytes!("../assets/agents/antigravity.png");
pub const CLAUDE_MARK: &[u8] = include_bytes!("../assets/agents/claude-code.png");

pub fn frames_for(animation: meerkat::config::DesktopAnimation) -> Vec<RgbaImage> {
    match animation {
        meerkat::config::DesktopAnimation::Custom => Vec::new(),
        meerkat::config::DesktopAnimation::Meerkat => sprite_frames(SENTRY_ATLAS, 25),
        meerkat::config::DesktopAnimation::Otter => sprite_frames(
            include_bytes!("../assets/desktop-otter/otter-atlas.png"),
            meerkat::animation::OTTER_FRAME_COUNT as u32,
        ),
    }
}
pub const SLEEP_START: usize = 25;
pub const BURROW_START: usize = SLEEP_START + 4;
pub const BURROW_LAST: usize = BURROW_START + 8;
pub const OTTER_SLEEP_START: usize = meerkat::animation::OTTER_FRAME_COUNT;
pub const OTTER_SLEEP_END: usize = OTTER_SLEEP_START + meerkat::animation::OTTER_SLEEP_FRAME_COUNT;

pub fn desktop_frames(animation: meerkat::config::DesktopAnimation) -> Vec<RgbaImage> {
    let mut frames = frames_for(animation);
    match animation {
        meerkat::config::DesktopAnimation::Meerkat => {
            frames.extend(sprite_frames(
                include_bytes!("../assets/desktop-sentry/activity-atlas.png"),
                (BURROW_LAST + 1 - SLEEP_START) as u32,
            ));
        }
        meerkat::config::DesktopAnimation::Otter => {
            frames.extend(sprite_frames(
                include_bytes!("../assets/desktop-otter/sleep-atlas.png"),
                meerkat::animation::OTTER_SLEEP_FRAME_COUNT as u32,
            ));
        }
        meerkat::config::DesktopAnimation::Custom => {}
    }
    frames
}
/// The front-facing sentry pose alone, without the app icon's tile.
pub fn sentry_portrait() -> RgbaImage {
    let sheet = image::load_from_memory(SENTRY_ATLAS)
        .expect("embedded pet PNG")
        .to_rgba8();
    crop_imm(&sheet, 0, 0, TEXTURE_SIZE, TEXTURE_SIZE).to_image()
}
fn sprite_frames(bytes: &[u8], count: u32) -> Vec<RgbaImage> {
    let sheet = image::load_from_memory(bytes)
        .expect("embedded pet PNG")
        .to_rgba8();
    assert_eq!(sheet.dimensions(), (TEXTURE_SIZE * count, TEXTURE_SIZE));
    (0..count)
        .map(|i| crop_imm(&sheet, i * TEXTURE_SIZE, 0, TEXTURE_SIZE, TEXTURE_SIZE).to_image())
        .collect()
}
/// Static template glyph shared by the Windows tray and macOS menu bar.
pub fn tray_icon(renderer: &gpui_kit::SvgRenderer) -> tray_icon::Icon {
    #[cfg(target_os = "windows")]
    return windows_tray_icon(renderer, crate::windows_tray::taskbar_is_dark());
    #[cfg(not(target_os = "windows"))]
    tray_from_pixels(menu_bar_pixels(renderer))
}

#[cfg(not(target_os = "windows"))]
fn menu_bar_pixels(renderer: &gpui_kit::SvgRenderer) -> RgbaImage {
    // Keep the 22pt @2x canvas and fit the paw into a centered 16pt square.
    const CANVAS: u32 = 44;
    const GLYPH: u32 = 32;
    let inset = i64::from((CANVAS - GLYPH) / 2);
    let mut canvas = RgbaImage::new(CANVAS, CANVAS);
    image::imageops::replace(&mut canvas, &tray_pixels(renderer, GLYPH, 0), inset, inset);
    canvas
}

fn tray_pixels(renderer: &gpui_kit::SvgRenderer, side: u32, tint: u8) -> RgbaImage {
    use gpui_kit::{AssetSource, SvgSize, assets::IconName, size};

    let svg = crate::gpui_dev::WorkspaceIcons
        .load(&IconName::PawPrint.path())
        .expect("load settings pet icon")
        .expect("bundled settings pet icon");
    let svg = renderer.parse_svg(&svg).expect("valid settings pet SVG");
    let image = renderer
        .render_parsed(&svg, SvgSize::ExactSize(size(side.into(), side.into())))
        .expect("rasterize settings pet icon");
    let mut pixels = image.as_bytes(0).expect("rendered pet icon frame").to_vec();
    // GPUI returns BGRA. Only the alpha channel is needed for a template icon.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[..3].fill(tint);
    }
    RgbaImage::from_raw(side, side, pixels).expect("valid tray pixel buffer")
}

#[cfg(target_os = "windows")]
pub fn windows_tray_icon(renderer: &gpui_kit::SvgRenderer, dark_taskbar: bool) -> tray_icon::Icon {
    let tint = if dark_taskbar { 255 } else { 0 };
    tray_from_pixels(tray_pixels(
        renderer,
        crate::windows_tray::small_icon_size(),
        tint,
    ))
}

fn tray_from_pixels(pixels: RgbaImage) -> tray_icon::Icon {
    let (width, height) = pixels.dimensions();
    tray_icon::Icon::from_rgba(pixels.into_raw(), width, height).expect("valid tray RGBA")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_tints_preserve_the_settings_glyph_alpha() {
        let renderer = gpui_kit::SvgRenderer::new(std::sync::Arc::new(()));
        let original = tray_pixels(&renderer, 44, 0);
        assert!(original.pixels().any(|pixel| pixel[3] == 0));
        assert!(original.pixels().any(|pixel| pixel[3] == 255));
        for color in [0, 255] {
            let tinted = tray_pixels(&renderer, 44, color);
            assert_eq!(tinted.dimensions(), original.dimensions());
            for (before, after) in original.pixels().zip(tinted.pixels()) {
                assert_eq!(after[3], before[3]);
                assert_eq!(&after.0[..3], &[color; 3]);
            }
        }
    }
    #[test]
    fn both_animation_atlases_have_complete_transparent_frames() {
        use meerkat::config::DesktopAnimation;
        for (animation, count) in [
            (DesktopAnimation::Meerkat, 25),
            (
                DesktopAnimation::Otter,
                meerkat::animation::OTTER_FRAME_COUNT,
            ),
        ] {
            let frames = frames_for(animation);
            assert_eq!(frames.len(), count);
            for frame in frames {
                assert_eq!(frame.dimensions(), (256, 256));
                assert!(frame.pixels().any(|p| p[3] == 0));
                assert!(frame.pixels().any(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn otter_moves_paws_and_head_while_belly_feet_and_water_stay_fixed() {
        let frames = frames_for(meerkat::config::DesktopAnimation::Otter);
        let (mut movement, mut nod) = (0, 0);
        for frame in &frames[1..] {
            for (x, y, pixel) in frame.enumerate_pixels() {
                if !(44..207).contains(&x) || y >= 161 {
                    assert_eq!(pixel, frames[0].get_pixel(x, y), "body moved at {x},{y}");
                } else if pixel != frames[0].get_pixel(x, y) {
                    movement += 1;
                    nod += usize::from(y < 80);
                }
            }
        }
        assert!(
            movement > 100_000,
            "the shell smash must be clearly visible"
        );
        assert!(nod > 0, "the head should nod with each strike");
    }

    #[test]
    fn otter_sleep_frames_drift_smoothly_with_transparent_margins() {
        let frames = desktop_frames(meerkat::config::DesktopAnimation::Otter);
        assert_eq!(frames.len(), OTTER_SLEEP_END);
        let sleep = &frames[OTTER_SLEEP_START..OTTER_SLEEP_END];
        let mut water_x_centers = Vec::with_capacity(sleep.len());
        let mut otter_x_centers = Vec::with_capacity(sleep.len());
        for frame in sleep {
            assert_eq!(frame.dimensions(), (256, 256));
            assert!(frame.pixels().any(|p| p[3] == 0));
            assert!(frame.pixels().any(|p| p[3] == 255));
            let (mut water_sum_x, mut water_count) = (0u64, 0u64);
            let (mut otter_sum_x, mut otter_count) = (0u64, 0u64);
            for (x, _, pixel) in frame.enumerate_pixels() {
                if pixel[3] >= 128 {
                    water_sum_x += u64::from(x);
                    water_count += 1;
                    // Warm otter fur has R > B, whereas the surrounding teal water has B > R.
                    if pixel[0] > pixel[2].saturating_add(15) {
                        otter_sum_x += u64::from(x);
                        otter_count += 1;
                    }
                }
            }
            assert!(water_count > 10_000);
            assert!(otter_count > 4_000);
            water_x_centers.push(water_sum_x as f64 / water_count as f64);
            otter_x_centers.push(otter_sum_x as f64 / otter_count as f64);
        }
        let water_span = water_x_centers
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
            - water_x_centers
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
        let otter_span = otter_x_centers
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
            - otter_x_centers
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
        assert!(
            water_span < 1.0,
            "outer water silhouette should stay anchored (span {:.2}px)",
            water_span
        );
        assert!(
            otter_span > 10.0,
            "sleeping otters should visibly sway inside the fixed water (span {:.2}px)",
            otter_span
        );
    }
}

#[cfg(test)]
mod agent_icon_tests {
    use super::*;
    use meerkat_protocol::view::Provider;

    #[test]
    fn agent_marks_are_square_with_no_backdrop() {
        for (provider, mark) in [
            (Provider::Codex, CODEX_MARK),
            (Provider::Claude, CLAUDE_MARK),
            (Provider::Antigravity, ANTIGRAVITY_MARK),
        ] {
            let icon = image::load_from_memory(mark).unwrap().to_rgba8();
            let (w, h) = icon.dimensions();
            assert_eq!(w, h, "{provider:?} must be square");
            let alpha = |x: u32, y: u32| icon.get_pixel(x, y)[3];
            for (x, y) in [
                (0, 0),
                (w - 1, 0),
                (0, h - 1),
                (w - 1, h - 1),
                (0, h / 2),
                (w - 1, h / 2),
                (w / 2, 0),
                (w / 2, h - 1),
            ] {
                assert_eq!(alpha(x, y), 0, "{provider:?} has a backdrop at {x},{y}");
            }
            let opaque = icon.pixels().filter(|p| p[3] > 200).count();
            assert!(
                opaque * 10 > (w * h) as usize,
                "{provider:?} mark is too faint"
            );
        }
    }
}
