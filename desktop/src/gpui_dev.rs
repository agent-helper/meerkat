//! GPUI desktop window backed by the shared desktop State and Host worker.

mod activity;
mod answers;
mod approval;
mod attention;
mod cloud_account;
mod code_theme;
mod composer_bar;
mod context_picker;
mod devices;
#[cfg(feature = "diagnostics")]
mod diagnostics;
mod fork;
mod history;
#[cfg(test)]
mod history_keyboard_tests;
mod host_dialogs;
mod host_settings;
mod integration_banner;
mod mission;
mod panel;
mod panel_layout;
mod pet;
mod placement;
mod progress;
mod project_files;
mod project_workspaces;
mod projects;
mod queue;
mod send_motion;
mod settings;
mod settings_preview;
mod settings_shortcuts;
mod slash_menu;
mod status_monitor;
mod tab_groups;
#[cfg(test)]
mod tab_navigation_tests;
mod topbar;
mod transcript;

use self::transcript::Transcript;
use crate::{
    drafts::Notice,
    host_setup::{LocalSetupAction, LocalSetupEvent, SetupEnv, SetupFailure},
    hosts::worker::{HostWorker, WorkerOptions},
    remote_hosts::RemoteEnv,
    session_list,
    state::{
        ALERT_FINISH, AlertKind, Axis as PaneAxis, DIVIDER_CENTER_SNAP, Dir, Half, PaneNode,
        QuitChoice, QuitFlow, Selection, Side, State, WindowTab,
    },
    tray::Action as DesktopAction,
};
use gpui_kit::{
    component::{
        ActiveTheme, Disableable, Icon, IconName, Sizable, Theme, ThemeMode, TitleBar,
        button::{Button, ButtonVariants},
        input::{InputEvent, InputState, Textarea, TextareaState},
        menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
        scroll::{ScrollableElement, ScrollbarMode},
    },
    prelude::FluentBuilder,
    *,
};
use meerkat::{config::Appearance, instance::ActivationListener};
use meerkat_presentation::language::Locale;
use meerkat_protocol::view::{ClientReplyPayload, HostId, Provider};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

gpui_kit::assets::icon_assets!(
    pub(crate) WorkspaceIcons,
    [
        Activity,
        ArrowLeftRight,
        Circle,
        CircleDot,
        Clock,
        Columns2,
        Diff,
        Download,
        Focus,
        GitBranch,
        GitFork,
        GripHorizontal,
        Image,
        SlidersHorizontal,
        SquareArrowOutUpRight,
        PawPrint,
        Orbit,
        Pencil,
        Radio,
        Rows2,
        Keyboard,
        Laptop,
        PanelLeftDashed,
        PanelRightDashed,
        PanelsTopLeft,
        Server,
        Gauge,
        Shield,
        Sun,
        Settings,
        Undo2,
        X
    ]
);

fn monospace_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "Consolas"
    }
}

struct WorkspaceAssets;

impl AssetSource for WorkspaceAssets {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(asset) = crate::buddy::hardware::diagram_asset(path) {
            return Ok(Some(std::borrow::Cow::Borrowed(asset)));
        }
        if let Some(asset) = WorkspaceIcons.load(path)? {
            return Ok(Some(asset));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut assets = gpui_kit::assets::Assets.list(path)?;
        assets.extend(WorkspaceIcons.list(path)?);
        Ok(assets)
    }
}

#[cfg(test)]
mod icon_tests;

pub(crate) fn run(
    state: State,
    setup: Result<SetupEnv, String>,
    activation: Option<ActivationListener>,
) -> Result<(), Box<dyn std::error::Error>> {
    let launch_error = Rc::new(RefCell::new(None));
    let window_error = launch_error.clone();
    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(WorkspaceAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            #[cfg(target_os = "macos")]
            if let Err(error) = crate::macos::install_dock_icon() {
                log::warn!("{error}");
            }
            #[cfg(not(target_os = "macos"))]
            cx.activate(true);
            bind_workspace_keys(cx);
            install_theme(&state.config, cx.window_appearance(), cx);
            let [width, height] = placement::initial_main_size(
                state.config.main_window_size,
                state.config.main_window_position.as_ref(),
                &crate::monitors::available(),
            );
            let placement = state.config.main_window_position.clone();
            let maximized = state.config.main_window_maximized;
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(width), px(height)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    traffic_light_position: None,
                    ..TitleBar::title_bar_options()
                }),
                #[cfg(target_os = "macos")]
                window_background: WindowBackgroundAppearance::Transparent,
                ..TitleBar::window_options()
            };
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Conversation::new(state, setup, activation, window, cx))
            });
            cx.spawn(async move |cx| {
                let opened = opening.await;
                cx.update(|cx| match opened {
                    Ok((handle, view)) => {
                        let _ = handle.update(cx, |_, window, cx| {
                            if let Some(placement) = &placement {
                                placement::restore(window, placement, cx);
                            }
                            #[cfg(target_os = "macos")]
                            gpui_kit::base::Root::update(window, cx, |root, _, _| {
                                root.style().background = Some(transparent_black().into());
                            });
                        });
                        if maximized {
                            // Native position restoration is queued on the foreground executor.
                            // Zoom after the move so the saved monitor owns the maximized window.
                            cx.spawn(async move |cx| {
                                let _ = handle.update(cx, |_, window, _| {
                                    if !placement::main_is_maximized(window) {
                                        window.zoom_window();
                                    }
                                });
                            })
                            .detach();
                        }
                        #[cfg(feature = "diagnostics")]
                        diagnostics::start(view.clone(), handle, cx);
                        let view = view.downgrade();
                        cx.on_app_quit(move |cx| {
                            let _ = view.update(cx, |view, _| view.state.flush());
                            async {}
                        })
                        .detach();
                    }
                    Err(error) => {
                        *window_error.borrow_mut() = Some(error.to_string());
                        cx.quit();
                    }
                });
            })
            .detach();
        });
    if let Some(error) = launch_error.take() {
        return Err(format!("Cannot open Meerkat (GPUI): {error}").into());
    }
    Ok(())
}

#[cfg(test)]
fn init_test_theme(cx: &mut App) {
    gpui_kit::init(cx);
    install_theme(&Default::default(), cx.window_appearance(), cx);
}

struct AppTheme(
    &'static crate::theme::BuiltinTheme,
    meerkat::config::FontSizes,
);
impl Global for AppTheme {}

fn install_theme(config: &meerkat::config::Config, system: WindowAppearance, cx: &mut App) {
    let mode = match config.appearance {
        Appearance::System => ThemeMode::from(system),
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    let selected = crate::theme::for_mode(&config.themes, mode);
    if cx
        .try_global::<AppTheme>()
        .is_some_and(|active| active.0.id == selected.id && active.1 == config.font_sizes)
    {
        return;
    }
    cx.set_global(AppTheme(selected, config.font_sizes));
    Theme::change(mode, None, cx);
    let palette = &selected.palette;
    Theme::update(cx, |theme| {
        theme.highlight_theme = code_theme::one(mode);
        theme.font_family = "Arial".into();
        // The root rem also sizes controls, spacing, and icons.
        theme.font_size = px(f32::from(config.font_sizes.interface) / 0.875);
        theme.mono_font_size = px(f32::from(config.font_sizes.code));
        theme.scrollbar_mode = ScrollbarMode::Scrolling;
        // Preserve translucent foreground colors in both appearances.
        theme.colors.scrollbar_thumb = color(palette.text).opacity(0.35);
        theme.colors.scrollbar_thumb_hover = color(palette.text).opacity(0.5);
        theme.radius = px(7.);
        theme.radius_lg = px(10.);
        theme.colors.background = color(palette.bg);
        theme.colors.foreground = color(palette.text);
        theme.colors.sidebar = color(palette.sidebar);
        theme.colors.sidebar_foreground = color(palette.text);
        theme.colors.sidebar_accent = color(palette.row_active);
        theme.colors.border = color(palette.border);
        theme.colors.muted = color(palette.muted_background);
        theme.colors.muted_foreground = color(palette.muted);
        theme.colors.danger = color(palette.error);
        #[cfg(windows)]
        {
            // The caption close icon uses this token over the red danger fill.
            theme.colors.danger_foreground = color(palette.bg);
        }
        theme.colors.accent = color(palette.control_highlight);
        theme.colors.accent_foreground = color(palette.control_highlight_text);
        theme.colors.input = color(palette.control_border).blend(color(palette.text).opacity(0.18));
        theme.colors.switch = color(palette.control_border);
        theme.colors.switch_thumb = color(if mode == ThemeMode::Dark {
            palette.text
        } else {
            palette.on_accent
        });
        theme.colors.ring = color(palette.accent);
        theme.colors.link = color(palette.accent);
        theme.colors.popover = color(palette.popover);
        theme.colors.popover_foreground = color(palette.text);
        theme.colors.primary = color(palette.accent);
        theme.colors.primary_hover = color(palette.accent).blend(color(palette.text).opacity(0.08));
        theme.colors.primary_active =
            color(palette.accent).blend(color(palette.text).opacity(0.16));
        theme.colors.primary_foreground = color(palette.on_accent);
        theme.colors.secondary = color(palette.button);
        theme.colors.secondary_foreground = color(palette.text);
        theme.colors.secondary_hover = color(palette.button_hover);
        theme.colors.secondary_active = color(palette.row_active);
        theme.colors.list_hover = color(palette.row_hover);
        theme.colors.list_active = color(palette.row_active);
        theme.colors.success = color(palette.success);
        theme.colors.warning = color(palette.warn);
    });
}

fn color(value: crate::theme::Rgba) -> Hsla {
    rgba(u32::from_be_bytes(value.to_srgba_unmultiplied())).into()
}

fn content_font_size(cx: &App) -> Pixels {
    px(f32::from(cx.global::<AppTheme>().1.content))
}

fn palette(cx: &App) -> crate::theme::Palette {
    cx.global::<AppTheme>().0.palette
}

#[cfg(test)]
mod theme_tests {
    use super::install_theme;
    use crate::theme::{Rgba, contrast};
    use gpui_kit::{Hsla, TestAppContext, WindowAppearance, component::ActiveTheme};

    #[gpui_kit::test]
    fn dark_menu_highlight_contrasts_with_popover_and_text(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            install_theme(&Default::default(), WindowAppearance::Dark, cx);
            let opaque_rgb = |color: Hsla| {
                let [r, g, b, a] = u32::from(gpui_kit::Rgba::from(color)).to_be_bytes();
                assert_eq!(a, 255);
                Rgba::from_rgb(r, g, b)
            };
            let theme = cx.theme();
            let highlight = opaque_rgb(theme.tokens.accent.background.as_solid().unwrap());
            let menu = opaque_rgb(theme.popover);
            let text = opaque_rgb(theme.accent_foreground);
            let background_ratio = contrast(highlight, menu);
            assert!(
                background_ratio >= 3.0,
                "menu highlight against popover is {background_ratio:.2}:1"
            );
            let text_ratio = contrast(highlight, text);
            assert!(
                text_ratio >= 4.5,
                "text on menu highlight is {text_ratio:.2}:1"
            );
        });
    }
}

fn surface_overlay(cx: &App, opacity: f32) -> Hsla {
    // Composite over the actual glass rather than replacing it with a fixed
    // gray that can coincide with the material's current brightness.
    color(palette(cx).glass_tint).opacity(opacity)
}

fn sidebar_fill(cx: &App) -> Hsla {
    #[cfg(target_os = "macos")]
    {
        // Tint only the backdrop, not the controls. Keep the native material
        // visible at 25% while limiting bright wallpaper's effect on contrast.
        const SIDEBAR_TINT_OPACITY: f32 = 0.75;
        color(palette(cx).sidebar).opacity(SIDEBAR_TINT_OPACITY)
    }
    #[cfg(not(target_os = "macos"))]
    cx.theme().sidebar
}

#[derive(Default)]
struct HorizontalSlide {
    target: f32,
    from: f32,
    started: Option<Instant>,
}

impl HorizontalSlide {
    fn progress(&mut self, target: f32, window: &Window, cx: &App) -> f32 {
        let now = Instant::now();
        let (current, _) = self.frame(now);
        if cx.reduce_motion() || !window.is_visible() {
            self.target = target;
            self.started = None;
        } else if self.target != target {
            self.from = current;
            self.target = target;
            self.started = Some(now);
        }
        let (progress, moving) = self.frame(now);
        if moving {
            window.request_animation_frame();
        }
        progress
    }

    fn frame(&self, now: Instant) -> (f32, bool) {
        let Some(started) = self.started else {
            return (self.target, false);
        };
        let time = now.duration_since(started).as_secs_f32() / 0.18;
        if time >= 1. {
            return (self.target, false);
        }
        let eased = 1. - (1. - time).powi(3);
        (self.from + (self.target - self.from) * eased, true)
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn horizontal_slide_reaches_both_endpoints() {
    let start = Instant::now();
    let opening = HorizontalSlide {
        target: 1.,
        from: 0.,
        started: Some(start),
    };
    let (midpoint, moving) = opening.frame(start + Duration::from_millis(90));
    assert!(moving && (0. ..1.).contains(&midpoint));
    assert_eq!(
        opening.frame(start + Duration::from_millis(180)),
        (1., false)
    );

    let closing = HorizontalSlide {
        target: 0.,
        from: midpoint,
        started: Some(start),
    };
    assert_eq!(closing.frame(start), (midpoint, true));
    assert_eq!(
        closing.frame(start + Duration::from_millis(180)),
        (0., false)
    );
}

#[derive(Default)]
struct TabHighlight {
    target: Option<(WindowTab, Bounds<Pixels>)>,
    motion: Option<TabHighlightMotion>,
}

impl TabHighlight {
    fn sample(
        &mut self,
        tab: &WindowTab,
        bounds: Bounds<Pixels>,
        now: Instant,
        animate: bool,
    ) -> (Bounds<Pixels>, bool) {
        if !animate {
            self.motion = None;
        } else if let Some((previous, previous_bounds)) = &self.target
            && previous != tab
        {
            let from = self.motion.as_ref().map_or(*previous_bounds, |motion| {
                motion.frame(*previous_bounds, now).0
            });
            self.motion = (from != bounds).then_some(TabHighlightMotion { from, started: now });
        }
        match &mut self.target {
            Some((previous, previous_bounds)) if previous == tab => *previous_bounds = bounds,
            _ => self.target = Some((tab.clone(), bounds)),
        }
        let Some(motion) = &self.motion else {
            return (bounds, false);
        };
        let (bounds, moving) = motion.frame(bounds, now);
        if !moving {
            self.motion = None;
        }
        (bounds, moving)
    }
}

struct TabHighlightMotion {
    from: Bounds<Pixels>,
    started: Instant,
}

impl TabHighlightMotion {
    fn frame(&self, to: Bounds<Pixels>, now: Instant) -> (Bounds<Pixels>, bool) {
        let elapsed = now.saturating_duration_since(self.started);
        if elapsed >= Duration::from_millis(300) {
            return (to, false);
        }

        // Compress the recorded motion in time so the springs and their delay
        // keep the same proportions.
        let elapsed = elapsed.mul_f32(1.6);
        const LEADING: SpringConfig = SpringConfig::new(23. * 23., 2. * 23., 1.);
        const TRAILING: SpringConfig = SpringConfig::new(16.5 * 16.5, 2. * 16.5, 1.);
        let progress = |spring: SpringConfig, elapsed: Duration| {
            spring
                .step(SpringState::default(), 1., elapsed.as_secs_f32())
                .position
        };
        let lead = progress(LEADING, elapsed);
        let trail = progress(TRAILING, elapsed.saturating_sub(Duration::from_millis(24)));
        let (left, right) = if to.center().x >= self.from.center().x {
            (trail, lead)
        } else {
            (lead, trail)
        };
        let left = self.from.left() + (to.left() - self.from.left()) * left;
        let right = self.from.right() + (to.right() - self.from.right()) * right;
        (
            Bounds::new(point(left, to.top()), size(right - left, to.size.height)),
            true,
        )
    }
}

#[cfg(test)]
mod tab_highlight_tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn leading_edge_stretches_in_both_directions_and_settles() {
        let left = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(28.)));
        let right = Bounds::new(point(px(104.), px(0.)), size(px(100.), px(28.)));
        let left_tab =
            WindowTab::Conversation(Selection::Draft(crate::state::sessions::DraftId(1)));
        let right_tab = WindowTab::ProjectFiles("main.rs".into());
        let start = Instant::now();
        for (from_tab, from, to_tab, to) in [
            (&left_tab, left, &right_tab, right),
            (&right_tab, right, &left_tab, left),
        ] {
            let mut highlight = TabHighlight::default();
            assert_eq!(highlight.sample(from_tab, from, start, true), (from, false));
            assert_eq!(highlight.sample(to_tab, to, start, true), (from, true));
            let (middle, moving) =
                highlight.sample(to_tab, to, start + Duration::from_millis(65), true);
            assert!(moving && middle.size.width > from.size.width);
            assert_eq!(middle.size.height, to.size.height);
            assert_eq!(
                highlight.sample(to_tab, to, start + Duration::from_millis(300), true),
                (to, false)
            );
        }
    }

    #[::core::prelude::v1::test]
    fn switching_again_starts_at_the_painted_bounds_and_reduced_motion_snaps() {
        let first = WindowTab::Conversation(Selection::Draft(crate::state::sessions::DraftId(1)));
        let second = WindowTab::ProjectFiles("main.rs".into());
        let left = Bounds::new(point(px(0.), px(0.)), size(px(136.), px(28.)));
        let right = Bounds::new(point(px(140.), px(0.)), size(px(112.), px(28.)));
        let now = Instant::now();
        let mut highlight = TabHighlight::default();
        highlight.sample(&first, left, now, true);
        highlight.sample(&second, right, now, true);
        let interruption = now + Duration::from_millis(100);
        let (painted, _) = highlight.sample(&second, right, interruption, true);
        assert_eq!(
            highlight.sample(&first, left, interruption, true),
            (painted, true)
        );
        assert_eq!(
            highlight.sample(&first, left, interruption, false),
            (left, false)
        );
    }
}

fn agent_icon(provider: Provider, size: f32) -> AnyElement {
    use std::sync::OnceLock;
    static CODEX: OnceLock<Arc<gpui_kit::Image>> = OnceLock::new();
    static ANTIGRAVITY: OnceLock<Arc<gpui_kit::Image>> = OnceLock::new();
    static CLAUDE: OnceLock<Arc<gpui_kit::Image>> = OnceLock::new();
    let (image, bytes) = match provider {
        Provider::Codex => (&CODEX, crate::assets::CODEX_MARK),
        Provider::Claude => (&CLAUDE, crate::assets::CLAUDE_MARK),
        Provider::Antigravity => (&ANTIGRAVITY, crate::assets::ANTIGRAVITY_MARK),
    };
    img(image
        .get_or_init(|| {
            Arc::new(gpui_kit::Image::from_bytes(
                ImageFormat::Png,
                bytes.to_vec(),
            ))
        })
        .clone())
    .size(px(size))
    .flex_none()
    .into_any_element()
}

fn reading_column() -> Div {
    div().w_full().min_w_0().max_w(px(720.)).mx_auto()
}

// Messages, pending questions and the composer share the same usable width.
fn reading_container() -> Div {
    div().w_full().min_w_0().px(px(28.))
}

#[derive(Clone, PartialEq)]
struct HistoryRow {
    provider: Provider,
    selection: Selection,
    title: SharedString,
    source: Option<meerkat_protocol::view::SessionSourceInfo>,
    host: HostId,
    host_name: SharedString,
    project_id: Option<String>,
    project: SharedString,
    search_title: String,
    search_project: String,
    status: session_list::Status,
    view_only: bool,
    updated_ms: i64,
}

#[derive(PartialEq, Eq)]
struct HistoryFilter {
    tab: crate::state::SearchTab,
    query: String,
    project: Option<(HostId, String)>,
    scope: crate::state::HostScope,
    status: session_list::Filter,
    workspace: Option<WorkspaceHistoryFilter>,
    preview: Option<history::Preview>,
}

#[derive(Clone, PartialEq, Eq)]
struct WorkspaceHistoryFilter {
    active: Option<u64>,
    revision: u64,
    hosts: Rc<[(HostId, String, bool)]>,
}

struct Conversation {
    state: State,
    cloud_account: Entity<cloud_account::Account>,
    worker: Option<HostWorker>,
    panes: HashMap<Selection, Pane>,
    send_flights: HashMap<Selection, send_motion::Flight>,
    panel_ui: panel::PanelUi,
    preview_width: Option<f32>,
    reading_anchors: HashMap<Selection, (u64, Pixels)>,
    history: Rc<Vec<HistoryRow>>,
    history_sources: Vec<(HostId, Arc<ClientReplyPayload>)>,
    history_queries: HashMap<HostId, meerkat_protocol::view::HistoryQuery>,
    history_query_bases: HashMap<HostId, std::sync::Weak<ClientReplyPayload>>,
    history_locale: Locale,
    history_scroll: UniformListScrollHandle,
    history_focus: FocusHandle,
    history_input: Entity<InputState>,
    history_command_index: usize,
    search_input: Entity<InputState>,
    search_command_index: usize,
    search_scroll: UniformListScrollHandle,
    search_return_focus: Option<FocusHandle>,
    sidebar_rows: Rc<Vec<history::Row>>,
    sidebar_peek: topbar::Peek,
    settings_controls: settings::Controls,
    host_dialogs: host_dialogs::Dialogs,
    peer_inputs: devices::PeerInputs,
    runtime_inputs: host_settings::RuntimeInputs,
    tab_search: topbar::TabSearch,
    find_input: Entity<InputState>,
    _find_events: Subscription,
    tab_highlight: Rc<RefCell<TabHighlight>>,
    tab_scroll: ScrollHandle,
    tab_overflow: Rc<Cell<bool>>,
    tab_reveal: Rc<Cell<TabReveal>>,
    search_rows: Rc<Vec<history::Row>>,
    history_filter: Option<HistoryFilter>,
    history_limits: history::GroupLimits,
    history_collapsed: std::collections::HashSet<(HostId, Option<String>)>,
    project_dialog: Option<projects::DialogKind>,
    session_browser: Option<Entity<project_files::Browser>>,
    project_browsers: HashMap<std::path::PathBuf, Entity<project_files::Browser>>,
    search_filter: Option<HistoryFilter>,
    _search_events: [Subscription; 2],
    workspace_focus: FocusHandle,
    mission_focus: FocusHandle,
    monitor_focus: FocusHandle,
    mission_slide: HorizontalSlide,
    dispatch_events: mpsc::UnboundedSender<DesktopAction>,
    alert_deadline: Option<Instant>,
    alert_timer: Option<Task<()>>,
    monitor_timer: Option<Task<()>>,
    _visibility: Subscription,
    _bounds: Subscription,
    configuration_save: Option<Task<()>>,
    #[cfg(target_os = "macos")]
    operation_window_open: bool,
    #[cfg(target_os = "macos")]
    operation_visibility: crate::macos::OperationWindowVisibility,
    #[cfg(target_os = "macos")]
    dock_hidden_at: Option<Instant>,
    #[cfg(target_os = "macos")]
    window_lifecycle: Option<Task<()>>,
    #[cfg(target_os = "macos")]
    quit_pending: bool,
    _tray: tray_icon::TrayIcon,
    tray_activity_label: Option<&'static str>,
    #[cfg(target_os = "windows")]
    _tray_theme_watch: Option<crate::windows_tray::ThemeWatch>,
    #[cfg(target_os = "windows")]
    _tray_theme_events: Task<()>,
    tray_menu: tray_icon::menu::Menu,
    pet: Option<(AnyWindowHandle, Entity<pet::Pet>)>,
    pet_opening: bool,
    sprite_import: Option<Task<()>>,
    _events: Task<()>,
}

impl Conversation {
    fn new(
        mut state: State,
        setup: Result<SetupEnv, String>,
        activation: Option<ActivationListener>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        cx.observe_window_appearance(window, |view, window, cx| {
            if view.state.config.appearance == Appearance::System {
                install_theme(&view.state.config, window.appearance(), cx);
            }
        })
        .detach();
        let dispatch_events = sender.clone();
        if !state.configuration_load_failed
            && let Some(root) = state.config_path.parent()
            && crate::update::enabled(root)
        {
            crate::update::check(root.to_owned(), sender.clone());
        }
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        {
            state.buddy = Some(crate::buddy::Devices::new(sender.clone()));
            state.sync_buddy();
        }
        if let Some(activation) = activation {
            let sender = sender.clone();
            let _ = std::thread::Builder::new()
                .name("meerkat-activation".into())
                .spawn(move || {
                    if let Err(error) = activation.serve(move || {
                        log::debug!("GPUI activation request received");
                        let _ = sender.send(DesktopAction::ShowChat);
                    }) {
                        log::warn!("Cannot listen for activation: {error}");
                    }
                });
        }
        let cloud_account = cx.new(|_| cloud_account::Account::new());
        if crate::cloud_account::configured_origin().is_some() {
            cx.observe(&cloud_account, |_, _, cx| cx.notify()).detach();
            cloud_account.update(cx, |account, cx| account.ensure_loaded(cx));
            cx.subscribe_in(
                &cloud_account,
                window,
                |view, _, event: &cloud_account::AccountEvent, window, cx| match event {
                    cloud_account::AccountEvent::OpenSettings => {
                        view.dispatch(
                            DesktopAction::OpenSettingsPage(crate::state::SettingsPage::Account),
                            window,
                            cx,
                        );
                    }
                },
            )
            .detach();
            cx.observe_window_activation(window, |view: &mut Self, window, cx| {
                if window.is_window_active() {
                    view.cloud_account
                        .update(cx, |account, cx| account.check_browser_if_pending(cx));
                }
            })
            .detach();
        }
        let mut check_at_startup = false;
        let worker = setup.and_then(|setup| {
            state.hosts.dev_command = crate::host_setup::dev_command(&setup.spec);
            let remote = RemoteEnv::for_current_user(&setup.spec, Default::default());
            let mut options = WorkerOptions::new(setup, remote);
            for (_, read) in &mut options.watches {
                if let meerkat_protocol::view::ClientOperation::ReadSnapshot {
                    cursor,
                    limit,
                    source_filter,
                } = read
                {
                    *read = meerkat_protocol::view::ClientOperation::ReadHistorySnapshot {
                        cursor: cursor.take(),
                        limit: *limit,
                        source_filter: *source_filter,
                        query: history::base_query(&state),
                    };
                }
            }
            check_at_startup = options.release.check_at_startup;
            HostWorker::spawn(
                options,
                Arc::new(move |action| {
                    let _ = sender.send(action);
                }),
            )
            .map_err(|error| error.to_string())
        });
        let worker = match worker {
            Ok(worker) => {
                state.hosts.set_startup_release_check(check_at_startup);
                state.start_hosts(state.local_policy());
                Some(worker)
            }
            Err(error) => {
                state.apply(DesktopAction::LocalSetup(LocalSetupEvent::Failed(
                    SetupFailure::Worker(error),
                )));
                None
            }
        };

        let events = cx.spawn_in(window, async move |view, cx| {
            while let Some(action) = receiver.recv().await {
                if view
                    .update_in(cx, |this, window, cx| this.dispatch(action, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        state.main_window_visible = window.is_visible();
        let visibility = cx.observe_window_visibility(window, |view, visibility, _, cx| {
            view.state.main_window_visible = visibility.is_visible();
            view.sync_menu_labels();
            view.state.sync_toasts();
            view.schedule_alerts(cx);
            view.sync_status_monitor_timer(cx);
            cx.notify();
        });
        #[cfg(windows)]
        let mut monitor_snapshot = None;
        let bounds = cx.observe_window_bounds(window, move |view, window, cx| {
            if !window.is_visible() || window.is_fullscreen() {
                return;
            }
            #[cfg(target_os = "macos")]
            if view.operation_visibility.exiting_full_screen() {
                // AppKit can report intermediate Space-animation bounds.
                return;
            }
            let maximized = placement::main_is_maximized(window);
            if maximized != view.state.config.main_window_maximized {
                view.state
                    .apply(DesktopAction::MainWindowMaximized(maximized));
                view.schedule_configuration_save(cx);
            }
            if maximized {
                return;
            }
            let size = window.viewport_size();
            if size.width > px(0.) && size.height > px(0.) {
                view.state.apply(DesktopAction::MainWindowResized([
                    size.width.into(),
                    size.height.into(),
                ]));
            }
            #[cfg(windows)]
            let position = {
                // WM_MOVE arrives repeatedly during a drag. Reuse the monitor
                // work areas and DPI briefly while still recording each position.
                let now = Instant::now();
                if monitor_snapshot
                    .as_ref()
                    .is_none_or(|(at, _)| now.duration_since(*at) >= Duration::from_millis(250))
                {
                    monitor_snapshot = Some((now, crate::monitors::available()));
                }
                monitor_snapshot
                    .as_ref()
                    .and_then(|(_, monitors)| placement::capture_with_monitors(window, monitors))
            };
            #[cfg(not(windows))]
            let position = placement::capture(window);
            if let Some(placement) = position {
                view.state.apply(DesktopAction::WindowMoved(
                    meerkat::positions::WindowKind::Main,
                    placement,
                ));
            }
            view.schedule_configuration_save(cx);
        });
        let tray_dispatch = dispatch_events.clone();
        let tray_icon = crate::assets::tray_icon(&cx.svg_renderer());
        let (tray, tray_menu) = crate::tray::create(tray_icon, move |action| {
            let _ = tray_dispatch.send(action);
        });
        #[cfg(target_os = "windows")]
        let (tray_theme_watch, tray_theme_events) = {
            let (sender, mut receiver) = mpsc::unbounded_channel();
            let watch = crate::windows_tray::ThemeWatch::new(move || {
                let _ = sender.send(());
            });
            let events = cx.spawn(async move |view, cx| {
                while receiver.recv().await.is_some() {
                    if view
                        .update(cx, |view, cx| {
                            let dark = crate::windows_tray::taskbar_is_dark();
                            if let Err(error) = view._tray.set_icon(Some(
                                crate::assets::windows_tray_icon(&cx.svg_renderer(), dark),
                            )) {
                                log::warn!("Cannot update taskbar icon: {error}");
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            });
            (watch, events)
        };
        let history_locale = state.locale();
        let history_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(history_locale.text("Search threads", "搜索会话"))
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(history_locale.text("Search threads and projects", "搜索会话和项目"))
        });
        let history_events = cx.subscribe_in(
            &history_input,
            window,
            |view, input, event, window, cx| match event {
                InputEvent::Change => {
                    view.history_command_index = 0;
                    view.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    view.dispatch(
                        DesktopAction::SetSessionQuery({
                            let query = input.read(cx).value();
                            if !view.state.sidebar_workspaces && query.starts_with('/') {
                                String::new()
                            } else {
                                query.to_string()
                            }
                        }),
                        window,
                        cx,
                    );
                }
                // Scoped Input keybindings own Enter, so each key confirms only once.
                InputEvent::PressEnter { .. } => {}
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            },
        );
        let search_events =
            cx.subscribe_in(
                &search_input,
                window,
                |view, input, event, window, cx| match event {
                    InputEvent::Change if view.state.quick_open.is_some() => {
                        view.search_command_index = 0;
                        view.search_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        view.dispatch(
                            DesktopAction::SetQuickOpenQuery({
                                let query = input.read(cx).value();
                                if view.state.quick_open.as_ref().is_some_and(|open| {
                                    open.tab == crate::state::SearchTab::History
                                }) && query.starts_with('/')
                                {
                                    String::new()
                                } else {
                                    query.to_string()
                                }
                            }),
                            window,
                            cx,
                        );
                    }
                    _ => {}
                },
            );
        let find_input = cx.new(|cx| InputState::new(window, cx));
        let find_events = cx.subscribe_in(&find_input, window, |view, input, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                if let Some(find) = &mut view.state.find {
                    find.query = input.read(cx).value().to_string();
                    find.current = None;
                    find.reveal = true;
                }
                cx.notify();
            }
        });
        let settings_controls = settings::Controls::new(&state, window, cx);
        let mut runtime_inputs = host_settings::RuntimeInputs::new(window, cx);
        runtime_inputs.sync(&state, window, cx);
        let peer_inputs = devices::PeerInputs::new(window, cx);
        peer_inputs.sync(&state, window, cx);
        let mut view = Self {
            state,
            cloud_account,
            worker,
            panes: HashMap::new(),
            send_flights: HashMap::new(),
            panel_ui: panel::PanelUi::default(),
            preview_width: None,
            reading_anchors: HashMap::new(),
            history: Rc::default(),
            history_sources: Vec::new(),
            history_queries: HashMap::new(),
            history_query_bases: HashMap::new(),
            history_locale,
            history_scroll: UniformListScrollHandle::new(),
            search_scroll: UniformListScrollHandle::new(),
            history_input,
            history_command_index: 0,
            search_input,
            search_command_index: 0,
            search_return_focus: None,
            sidebar_rows: Rc::default(),
            sidebar_peek: Default::default(),
            settings_controls,
            host_dialogs: Default::default(),
            peer_inputs,
            runtime_inputs,
            tab_search: topbar::TabSearch::new(window, cx),
            find_input,
            _find_events: find_events,
            tab_highlight: Rc::default(),
            tab_scroll: ScrollHandle::new(),
            tab_overflow: Rc::new(Cell::new(false)),
            tab_reveal: Rc::default(),
            search_rows: Rc::default(),
            history_filter: None,
            history_limits: Default::default(),
            history_collapsed: Default::default(),
            project_dialog: None,
            project_browsers: HashMap::new(),
            session_browser: None,
            search_filter: None,
            _search_events: [history_events, search_events],
            history_focus: cx.focus_handle().tab_stop(true),
            workspace_focus: cx.focus_handle(),
            mission_focus: cx.focus_handle(),
            monitor_focus: cx.focus_handle(),
            mission_slide: HorizontalSlide::default(),
            dispatch_events,
            alert_deadline: None,
            alert_timer: None,
            monitor_timer: None,
            _visibility: visibility,
            _bounds: bounds,
            configuration_save: None,
            #[cfg(target_os = "macos")]
            operation_window_open: true,
            #[cfg(target_os = "macos")]
            operation_visibility: Default::default(),
            #[cfg(target_os = "macos")]
            dock_hidden_at: None,
            #[cfg(target_os = "macos")]
            window_lifecycle: None,
            #[cfg(target_os = "macos")]
            quit_pending: false,
            _tray: tray,
            tray_activity_label: None,
            #[cfg(target_os = "windows")]
            _tray_theme_watch: tray_theme_watch,
            #[cfg(target_os = "windows")]
            _tray_theme_events: tray_theme_events,
            tray_menu,
            pet: None,
            pet_opening: false,
            sprite_import: None,
            _events: events,
        };
        if view.state.settings_open {
            view.state.apply(DesktopAction::LoginItemChecked(
                crate::system::login_item(),
                None,
            ));
        }
        view.refresh(window, cx);
        view.sync_companion(cx);
        #[cfg(target_os = "macos")]
        // A newly created visible window may still belong to a background app.
        // Apply the native show/activate path once when restoring the workspace.
        view.sync_operation_window(window, cx, true, false);
        view.send_commands();
        view.workspace_focus.focus(window, cx);
        #[cfg(windows)]
        placement::use_native_caption_drag(window);
        window.on_window_should_close(cx, {
            let view = cx.weak_entity();
            move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    view.dispatch(DesktopAction::CloseChat, window, cx);
                    #[cfg(not(any(target_os = "macos", windows)))]
                    window.minimize_window();
                });
                false
            }
        });
        view
    }

    fn send_commands(&mut self) {
        let commands = self.state.hosts.take_commands();
        if let Some(worker) = &self.worker {
            let queries = history::queries(self);
            for (host, query) in &queries {
                if self.history_queries.get(host) != Some(query) {
                    if !self
                        .history_queries
                        .get(host)
                        .is_some_and(|old| old.same_listing(query))
                    {
                        self.history_query_bases.remove(host);
                        if let Some((_, cached)) = self
                            .state
                            .hosts
                            .slot(host)
                            .and_then(|slot| slot.read_model.snapshot())
                        {
                            self.history_query_bases
                                .insert(host.clone(), Arc::downgrade(&cached.payload));
                        }
                    }
                    worker.send(crate::hosts::WorkerCommand::SetHistoryQuery(
                        host.clone(),
                        query.clone(),
                    ));
                }
            }
            self.history_query_bases
                .retain(|host, _| queries.contains_key(host));
            self.history_queries = queries;
            for command in commands {
                worker.send(command);
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn sync_operation_window(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        activate: bool,
        quit: bool,
    ) {
        if self.quit_pending {
            return;
        }
        self.quit_pending = quit;
        let open = !quit
            && (self.state.operation_windows_open()
                || matches!(self.state.quit, QuitFlow::Confirm { .. }));
        if open == self.operation_window_open && !activate && !quit {
            return;
        }
        log::debug!("GPUI window lifecycle: open={open}, activate={activate}, quit={quit}");
        let was_open = self.operation_window_open;
        self.operation_window_open = open;
        if !open {
            self.state.main_window_visible = false;
        }
        let visibility = self.operation_visibility.set_open(window, open, cx);
        self.window_lifecycle = Some(cx.spawn(async move |view, cx| {
            let result = visibility.await;
            let hidden = view.update(cx, |view, cx| {
                if let Err(error) = result {
                    log::error!("GPUI window lifecycle failed: {error}");
                    view.quit_pending = false;
                    view.operation_window_open = was_open;
                    view.state.error = Some(error.into());
                    cx.notify();
                    return None;
                }
                if open {
                    view.dock_hidden_at = None;
                } else if was_open {
                    view.dock_hidden_at = Some(Instant::now());
                }
                Some(view.dock_hidden_at)
            });
            if quit && let Ok(Some(hidden)) = hidden {
                if let Some(delay) = crate::macos::exit_delay(hidden, Instant::now()) {
                    cx.background_executor().timer(delay).await;
                }
                cx.update(|cx| cx.quit());
            }
        }));
    }

    fn schedule_configuration_save(&mut self, cx: &mut Context<Self>) {
        self.configuration_save = self.state.save_delay().map(|delay| {
            let timer = cx.background_executor().timer(delay);
            cx.spawn(async move |view, cx| {
                timer.await;
                let _ = view.update(cx, |view, cx| {
                    view.state.flush();
                    // Saving can expose an error after the interaction has rendered.
                    cx.notify();
                });
            })
        });
    }

    fn dispatch(&mut self, action: DesktopAction, window: &mut Window, cx: &mut Context<Self>) {
        let started = Instant::now();
        if let DesktopAction::WindowMoved(..) = &action {
            self.state.apply(action);
            self.schedule_configuration_save(cx);
            return;
        }
        if matches!(
            action,
            DesktopAction::ToggleWorkspaceProject(_) | DesktopAction::ToggleWorkspaceHost(..)
        ) {
            self.state.apply(action);
            self.history_filter = None;
            self.send_commands();
            self.refresh_history_rows();
            cx.notify();
            return;
        }
        let selected = self.state.chat.selection.clone();
        let previous_window_tab = self.state.active_window_tab();
        let project_tab_count = self.state.project_file_tabs().len();
        #[cfg(windows)]
        let close_window = matches!(&action, DesktopAction::CloseChat);
        let show_window = matches!(
            &action,
            DesktopAction::OpenChat | DesktopAction::ShowChat | DesktopAction::Settings
        );
        let reset_pet = matches!(&action, DesktopAction::ResetDesktopPosition);
        let refresh_companion_activity = matches!(
            &action,
            DesktopAction::ClientEvent { .. }
                | DesktopAction::HostReply { .. }
                | DesktopAction::RemoteHost(_)
                | DesktopAction::DisconnectRemote(_)
                | DesktopAction::ForgetRemoteHost(_)
                | DesktopAction::SetUseLocalHost(_)
                | DesktopAction::LocalSetup(_)
                | DesktopAction::SetRemoteConnection { .. }
        );
        let companion_changed = reset_pet
            || matches!(
                &action,
                DesktopAction::ToggleDesktop
                    | DesktopAction::ToggleDesktopAnimation
                    | DesktopAction::SetDesktopAnimation(_)
                    | DesktopAction::SetDesktopFps(_)
                    | DesktopAction::SetTrayStatus(_)
                    | DesktopAction::SetLanguage(_)
                    | DesktopAction::SaveDesktopSprite
                    | DesktopAction::SetDesktopSpritePlayback(_)
                    | DesktopAction::ConfigurationRecovered(..)
            );
        let mission_open = self.state.mission.is_some();
        let monitor_open = self.state.monitor.open;
        let settings_open = self.state.settings_open;
        let settings_usage = settings_open
            && matches!(
                self.state.settings_page(),
                crate::state::SettingsPage::Host(_)
            )
            && self.state.host_tab() == crate::state::HostTab::Usage;
        let appearance = self.state.config.appearance;
        let old_sizes = self.state.config.font_sizes;
        let selects_theme = matches!(&action, DesktopAction::SetTheme(_));
        let locale = self.state.locale();
        let hides_history = matches!(&action, DesktopAction::SetShowHistory(false));
        let opens_file = matches!(&action, DesktopAction::OpenProjectFile(..));
        let opens_project_files = matches!(&action, DesktopAction::OpenProjectFiles(..));
        let opens_search_result = matches!(&action, DesktopAction::SelectQuickOpen(..))
            || (self.state.quick_open.is_some() && opens_project_files);
        let closes_details = matches!(
            &action,
            DesktopAction::ClosePanel | DesktopAction::CloseFind
        );
        let focus = matches!(
            &action,
            DesktopAction::CloseFind
                | DesktopAction::ClosePanel
                | DesktopAction::FoldTabGroup(_)
                | DesktopAction::SelectQuickOpen(..)
                | DesktopAction::ShowTab(_)
                | DesktopAction::SelectPane(_)
                | DesktopAction::NewTab
                | DesktopAction::NewProjectSession(..)
                | DesktopAction::NewPane(_)
                | DesktopAction::ClosePane
                | DesktopAction::CloseTab(_)
                | DesktopAction::StepTab(_)
                | DesktopAction::NthTab(_)
                | DesktopAction::MovePane { .. }
                | DesktopAction::MergeTab { .. }
                | DesktopAction::PaneToTab(_)
                | DesktopAction::PaneToTabAt { .. }
                | DesktopAction::StepPane(_)
                | DesktopAction::ReopenTab
        );
        if focus {
            // Log only the action kind: action payloads can contain user text.
            let action_name = match &action {
                DesktopAction::ShowTab(_) => "ShowTab",
                DesktopAction::SelectPane(_) => "SelectPane",
                DesktopAction::StepTab(_) => "StepTab",
                DesktopAction::NthTab(_) => "NthTab",
                DesktopAction::NewTab => "NewTab",
                DesktopAction::CloseTab(_) => "CloseTab",
                DesktopAction::NewPane(_) => "NewPane",
                DesktopAction::ClosePane => "ClosePane",
                DesktopAction::MovePane { .. } => "MovePane",
                DesktopAction::MergeTab { .. } => "MergeTab",
                DesktopAction::PaneToTab(_) | DesktopAction::PaneToTabAt { .. } => "PaneToTab",
                DesktopAction::StepPane(_) => "StepPane",
                DesktopAction::ReopenTab => "ReopenTab",
                DesktopAction::SelectQuickOpen(..) => "SelectQuickOpen",
                DesktopAction::NewProjectSession(..) => "NewProjectSession",
                DesktopAction::CloseFind => "CloseFind",
                _ => "workspace",
            };
            log::trace!(target: "meerkat::ui_diagnostics", "workspace action={action_name} phase=before");
            self.log_workspace_diagnostics(window, cx);
        }
        let viewport = window.viewport_size();
        let sidebar_width = if !self.state.history_folded() {
            history::SIDEBAR_WIDTH
        } else {
            0.
        };
        self.state.tabs.content_size = Some((
            (f32::from(viewport.width)
                - sidebar_width
                - if self.state.session_sidebar_open && self.state.active_project_files().is_none()
                {
                    project_files::SIDEBAR_WIDTH
                } else {
                    0.
                })
            .max(0.),
            f32::from(viewport.height),
        ));
        let play_sprite = matches!(&action, DesktopAction::PlayDesktopSprite);
        // A draft becomes a session asynchronously. Carry only its own send animation
        // across that identity change, using the exact request ticket.
        if let DesktopAction::HostReply {
            host_id,
            ticket,
            reply: crate::hosts::HostReply::Done(Ok(reply)),
        } = &action
            && let ClientReplyPayload::SessionOpened(opened) = &reply.payload
            && let Some((&id, _)) = self
                .state
                .chat
                .drafts
                .iter()
                .find(|(_, draft)| draft.sent.as_ref() == Some(ticket))
            && let Some(flight) = self.send_flights.remove(&Selection::Draft(id))
        {
            self.send_flights
                .insert(Selection::session(host_id, &opened.session), flight);
        }
        let previous_tab = self.state.active_tab();
        if let DesktopAction::AppsFound(apps) = &action {
            self.panel_ui.set_app_icons(apps);
        }
        let previous_fold_strategy = self.state.config.session_fold_strategy;
        let quit = self.state.apply(action) || std::mem::take(&mut self.state.quit_ready);
        if self.state.config.session_fold_strategy != previous_fold_strategy {
            self.history_limits.clear();
            self.history_filter = None;
        }
        let applied = Instant::now();
        if opens_file
            || opens_project_files
            || self.state.project_file_tabs().len() != project_tab_count
        {
            project_files::sync(self, cx);
        }
        let window_tab = self.state.active_window_tab();
        let window_tab_changed = window_tab != previous_window_tab;
        if (window_tab_changed || opens_project_files || opens_file)
            && self.state.active_project_files().is_some()
        {
            self.sidebar_peek.reset();
            if let Some(browser) = self
                .state
                .active_project_files()
                .and_then(|root| self.project_browsers.get(root))
            {
                browser.update(cx, |browser, cx| {
                    if let Some(tab) = self.state.active_project_file_tab()
                        && let Ok(relative) = tab.path().strip_prefix(tab.root())
                        && !relative.as_os_str().is_empty()
                    {
                        browser.show_file(relative, tab.diff, opens_file, cx);
                    }
                    if opens_project_files {
                        browser.sidebar_collapsed = false;
                        cx.notify();
                    }
                    browser.refresh_git(cx);
                });
            }
        }
        if locale != self.state.locale() {
            let locale = self.state.locale();
            for browser in self
                .project_browsers
                .values()
                .chain(self.session_browser.iter())
            {
                browser.update(cx, |browser, cx| browser.set_locale(locale, cx));
            }
        }
        if self.state.active_tab() != previous_tab || selected != self.state.chat.selection {
            for pane in self.panes.values_mut() {
                pane.menu = None;
                pane.menu_dismiss = None;
            }
        }
        if settings_usage
            && !(self.state.settings_open
                && matches!(
                    self.state.settings_page(),
                    crate::state::SettingsPage::Host(_)
                )
                && self.state.host_tab() == crate::state::HostTab::Usage)
        {
            self.state.apply(DesktopAction::CloseUsage);
        }
        if self.state.settings_open && crate::cloud_account::configured_origin().is_some() {
            self.cloud_account
                .update(cx, |account, cx| account.ensure_loaded(cx));
        }
        self.runtime_inputs.sync(&self.state, window, cx);
        self.peer_inputs.sync(&self.state, window, cx);
        self.settings_controls.sync(&self.state, window, cx);
        topbar::close_stale_find(&mut self.state);
        if window_tab_changed {
            self.tab_reveal.set(TabReveal::default());
        }
        if let Some(request) = self.state.take_login_item_request() {
            let error = match request {
                crate::system::LoginItemRequest::Set(enabled) => {
                    crate::system::set_login_item(enabled).err()
                }
                crate::system::LoginItemRequest::Refresh => None,
            };
            self.state.apply(DesktopAction::LoginItemChecked(
                crate::system::login_item(),
                error,
            ));
        }
        #[cfg(target_os = "macos")]
        self.sync_operation_window(window, cx, show_window, quit);
        #[cfg(windows)]
        if close_window {
            self.state.main_window_visible = false;
            placement::set_main_window_visible(window, false);
        }
        #[cfg(not(target_os = "macos"))]
        if show_window || matches!(self.state.quit, QuitFlow::Confirm { .. }) {
            #[cfg(windows)]
            placement::set_main_window_visible(window, true);
            window.activate_window();
        }
        if reset_pet && let Some((handle, _)) = self.pet.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        if companion_changed {
            self.sync_companion(cx);
        } else if refresh_companion_activity {
            let activity = self.state.pet_activity();
            self.sync_tray_activity(activity);
            if let Some((handle, view)) = &self.pet
                && view.read(cx).activity != activity
            {
                let _ = handle.update(cx, |_, window, cx| {
                    view.update(cx, |pet, cx| pet.set_activity(activity, window, cx));
                });
            }
        }
        if play_sprite && let Some((handle, pet)) = &self.pet {
            let _ = handle.update(cx, |_, window, cx| {
                pet.update(cx, |pet, cx| pet.play(window, cx))
            });
        }
        let resized = old_sizes != self.state.config.font_sizes;
        if selects_theme || appearance != self.state.config.appearance || resized {
            install_theme(&self.state.config, window.appearance(), cx);
        }
        if resized {
            for pane in self.panes.values() {
                pane.transcript.update(cx, |transcript, cx| {
                    transcript.remeasure_text();
                    cx.notify();
                });
            }
            cx.refresh_windows();
        }
        for (language, code) in self.state.take_editor_opens() {
            let sender = self.dispatch_events.clone();
            let editor = match self.state.opener() {
                Some(crate::system::Opener::Editor(editor)) => Some(editor),
                _ => None,
            };
            cx.background_spawn(async move {
                if let Err(error) = crate::system::open_in_editor(&language, &code, editor) {
                    let _ = sender.send(DesktopAction::EditorFailed(error));
                }
            })
            .detach();
        }
        for url in self.state.take_url_opens() {
            let sender = self.dispatch_events.clone();
            cx.background_spawn(async move {
                if let Err(error) = meerkat::jump::open_url(&url) {
                    let _ = sender.send(DesktopAction::EditorFailed(format!(
                        "Cannot open {url}: {error}"
                    )));
                }
            })
            .detach();
        }
        if let Some(prompt) = self.state.take_port_forward_prompt() {
            let locale = self.state.locale();
            let view = cx.weak_entity();
            use gpui_kit::component::WindowExt;
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let view = view.clone();
                let host_id = prompt.host_id.clone();
                let remote_port = prompt.remote_port;
                let url = prompt.url.clone();
                let title = match locale {
                    Locale::English => format!("Forward port {remote_port} from {}?", prompt.host_name),
                    Locale::Chinese => format!("经 {} 转发端口 {remote_port} 并打开？", prompt.host_name),
                };
                let body = match locale {
                    Locale::English => format!(
                        "Open {url} in your local browser by forwarding localhost:{remote_port} on {} to local 127.0.0.1 over the encrypted peer tunnel. You can close active forwards in Settings → Host.",
                        prompt.host_name
                    ),
                    Locale::Chinese => format!(
                        "将通过加密连接把 {} 本机的 localhost:{remote_port} 转发到此电脑的 127.0.0.1，并在浏览器中打开 {url}。可随时在「设置 → 主机」关闭转发。",
                        prompt.host_name
                    ),
                };
                host_settings::settings_dialog(
                    dialog,
                    locale,
                    locale.text("Forward & Open", "转发并打开"),
                    gpui_kit::component::button::ButtonVariant::Primary,
                )
                .title(div().text_size(rems(15. / 16.)).child(title))
                .child(body)
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.dispatch(
                            DesktopAction::ConfirmPortForward {
                                host_id: host_id.clone(),
                                remote_port,
                                url: url.clone(),
                            },
                            window,
                            cx,
                        );
                    });
                    true
                })
            });
        }
        if self.state.take_apps_lookup() {
            let sender = self.dispatch_events.clone();
            cx.background_spawn(async move {
                let _ = sender.send(DesktopAction::AppsFound(crate::system::apps()));
            })
            .detach();
        }
        for open in self.state.take_file_opens() {
            let sender = self.dispatch_events.clone();
            cx.background_spawn(async move {
                if let Err(error) = crate::system::open_file(&open) {
                    let _ = sender.send(DesktopAction::EditorFailed(error));
                }
            })
            .detach();
        }
        for job in self.state.take_image_jobs() {
            let sender = self.dispatch_events.clone();
            cx.background_spawn(async move {
                let _ = sender.send(job.run());
            })
            .detach();
        }
        self.send_commands();
        // Tab navigation and other workspace changes share the save debounce.
        // Do not run atomic backup/replacement and fsync for every click.
        self.schedule_configuration_save(cx);
        self.refresh(window, cx);
        let refreshed = Instant::now();
        projects::sync_dialog(self, window, cx);
        if locale != self.state.locale() {
            let locale = self.state.locale();
            self.history_input.update(cx, |input, cx| {
                input.set_placeholder(locale.text("Search threads", "搜索会话"), window, cx)
            });
            self.search_input.update(cx, |input, cx| {
                input.set_placeholder(
                    locale.text("Search threads and projects", "搜索会话和项目"),
                    window,
                    cx,
                )
            });
            let placeholder = locale.text("Message", "输入消息");
            for pane in self.panes.values() {
                pane.input.update(cx, |input, cx| {
                    input.set_placeholder(placeholder, window, cx)
                });
            }
        }
        if quit {
            self.state.flush();
            if self.state.restart_for_update
                && let Err(e) = crate::update::relaunch()
            {
                log::error!("Cannot restart Meerkat: {e}");
            }
            #[cfg(not(target_os = "macos"))]
            cx.quit();
            return;
        }
        self.schedule_alerts(cx);
        self.sync_status_monitor_timer(cx);
        if hides_history || (!settings_open && self.state.settings_open) {
            self.workspace_focus.focus(window, cx);
        } else if !monitor_open && self.state.monitor.open {
            self.monitor_focus.focus(window, cx);
        } else if !mission_open && self.state.mission.is_some() {
            self.mission_focus.focus(window, cx);
        } else if (settings_open && !self.state.settings_open)
            || (monitor_open && !self.state.monitor.open)
            || (mission_open && self.state.mission.is_none())
            || (opens_search_result && self.state.quick_open.is_none())
            || closes_details
            || window_tab_changed
            || (focus && selected != self.state.chat.selection)
        {
            if self.state.active_project_files().is_some() {
                self.workspace_focus.focus(window, cx);
            } else if let Some((key, pane)) = self
                .state
                .chat
                .selection
                .as_ref()
                .and_then(|key| self.panes.get(key).map(|pane| (key, pane)))
            {
                focus_pane(
                    &self.state,
                    key,
                    &pane.input,
                    &self.workspace_focus,
                    window,
                    cx,
                );
            } else {
                self.workspace_focus.focus(window, cx);
            }
        }
        host_dialogs::sync(self, window, cx);
        if focus || self.state.active_tab() != previous_tab || selected != self.state.chat.selection
        {
            log::trace!(target: "meerkat::ui_diagnostics", "workspace phase=after-focus");
            self.log_workspace_diagnostics(window, cx);
        }
        if focus && started.elapsed() >= Duration::from_millis(16) {
            log::debug!(target: "meerkat::ui_performance",
                "workspace switch total_ms={} state_ms={} refresh_ms={} focus_ms={}",
                started.elapsed().as_millis(),
                applied.duration_since(started).as_millis(),
                refreshed.duration_since(applied).as_millis(),
                refreshed.elapsed().as_millis());
        }
        cx.notify();
    }

    // Event-driven snapshots only: no per-frame logging, message text or input contents.
    fn log_workspace_diagnostics(&self, window: &Window, cx: &App) {
        if !log::log_enabled!(target: "meerkat::ui_diagnostics", log::Level::Trace) {
            return;
        }
        let tab = self.state.active_tab();
        let panes = tab
            .as_ref()
            .map(|tab| self.state.panes_of(tab))
            .unwrap_or_default();
        log::trace!(target: "meerkat::ui_diagnostics",
            "workspace tab={:?} selected={:?} tabs={} panes={} input_style={:?} viewport={:?} a11y_active={} settings={} mission={}",
            tab.as_ref().map(selection_id), self.state.chat.selection.as_ref().map(selection_id),
            self.state.tab_order().len(), panes.len(), self.state.config.input_style,
            window.viewport_size(), window.is_a11y_active(), self.state.settings_open, self.state.mission.is_some());
        for key in panes {
            if let Some(pane) = self.panes.get(&key) {
                log::trace!(target: "meerkat::ui_diagnostics",
                    "pane id={} input_entity={:?} transcript_entity={:?} focused={}",
                    selection_id(&key), pane.input.entity_id(), pane.transcript.entity_id(),
                    pane.input.read(cx).focus_handle(cx).is_focused(window));
                pane.transcript.read(cx).log_diagnostics();
            } else {
                log::trace!(target: "meerkat::ui_diagnostics", "pane id={} view=missing", selection_id(&key));
            }
        }
    }

    fn submit_composer(&mut self, key: &Selection, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(key) {
            return;
        }
        let command = self
            .state
            .chat
            .composers
            .get(key)
            .map(|draft| draft.draft.as_str())
            .filter(|draft| !self.state.config.input_style.is_chat() && image_command(draft));
        if let Some(command) = command {
            self.pick_composer_images(key.clone(), Some(command.to_owned()), window, cx);
        } else {
            if !cx.reduce_motion()
                && window.is_visible()
                && let Some(pane) = self.panes.get(key)
                && let Some(draft) = self.state.chat.composers.get(key)
            {
                self.send_flights.insert(
                    key.clone(),
                    send_motion::Flight::new(
                        draft.draft.clone(),
                        pane.transcript.read(cx).last_id(),
                        pane.input_bounds.get().origin,
                        pane.drop_bounds.get(),
                    ),
                );
            }
            self.pane_action(key, DesktopAction::SendAgentMessage, window, cx);
        }
    }

    fn pick_composer_images(
        &mut self,
        key: Selection,
        command: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |view, cx| {
            let Ok(result) = picker.await else { return };
            let _ = view.update_in(cx, |view, window, cx| match result {
                Ok(Some(paths))
                    if !paths.is_empty()
                        && view.state.tab_of(&key).is_some()
                        && view.can_send(&key) =>
                {
                    if let Some(command) = command
                        && view
                            .state
                            .chat
                            .composers
                            .get(&key)
                            .is_some_and(|draft| draft.draft == command)
                    {
                        view.pane_action(
                            &key,
                            DesktopAction::SetAgentDraft(String::new()),
                            window,
                            cx,
                        );
                    }
                    let attachments = paths
                        .into_iter()
                        .map(crate::tray::Attachment::File)
                        .collect();
                    view.pane_action(&key, DesktopAction::AttachImages(attachments), window, cx);
                }
                Err(error) => {
                    view.state.error = Some(error.to_string());
                    cx.notify();
                }
                _ => {}
            });
        })
        .detach();
    }

    fn import_sprite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sprite_import.is_some() {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: None,
        });
        self.sprite_import = Some(cx.spawn_in(window, async move |view, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => Some(
                    cx.background_executor()
                        .spawn(async move { meerkat::custom_sprite::Sprite::import(paths) })
                        .await,
                ),
                Ok(Err(error)) => Some(Err(error.to_string())),
                _ => None,
            };
            let _ = view.update_in(cx, |view, window, cx| {
                view.sprite_import = None;
                if let Some(result) = result {
                    view.state.desktop_sprite_imported(result);
                }
                view.settings_controls.sync(&view.state, window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn import_sprite_files(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sprite_import.is_some()
            || paths.is_empty()
            || self.state.configuration_recovery_pending
        {
            return;
        }
        self.sprite_import = Some(cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { meerkat::custom_sprite::Sprite::import(paths) })
                .await;
            let _ = view.update_in(cx, |view, window, cx| {
                view.sprite_import = None;
                view.state.desktop_sprite_imported(result);
                view.settings_controls.sync(&view.state, window, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn sync_menu_labels(&self) {
        crate::tray::set_labels(
            &self.tray_menu,
            self.state.locale(),
            self.state.main_window_visible,
            self.state.config.show_desktop,
            self.state.config.animate_desktop,
        );
    }

    fn sync_tray_activity(&mut self, activity: crate::pet::PetActivity) {
        use crate::pet::PetActivity;
        let locale = self.state.locale();
        let label = match activity {
            PetActivity::Idle => locale.text("Idle", "空闲"),
            PetActivity::Busy => locale.text("Working", "工作中"),
            PetActivity::Attention => locale.text("Needs attention", "待处理"),
        };
        if self.tray_activity_label != Some(label) {
            match self._tray.set_tooltip(Some(format!("Meerkat · {label}"))) {
                Ok(()) => self.tray_activity_label = Some(label),
                Err(error) => self.state.system_error = Some(error.to_string()),
            }
        }
    }

    fn sync_companion(&mut self, cx: &mut Context<Self>) {
        let activity = self.state.pet_activity();
        self.sync_tray_activity(activity);
        let config = &self.state.config;
        self.sync_menu_labels();
        if !config.show_desktop {
            if let Some((handle, _)) = self.pet.take() {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        } else if let Some((handle, view)) = &self.pet {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |pet, cx| {
                    pet.set_activity(activity, window, cx);
                    pet.sync(config, self.state.custom_pet.sprite(), window, cx)
                });
            });
        } else if !self.pet_opening {
            self.pet_opening = true;
            let opening = pet::Pet::open(
                config,
                activity,
                self.state.custom_pet.sprite(),
                self.dispatch_events.clone(),
                self.tray_menu.clone(),
                cx,
            );
            cx.spawn(async move |view, cx| {
                let opened = opening.await;
                let handle = opened.as_ref().ok().map(|(handle, _)| *handle);
                let keep = view.update(cx, |view, cx| {
                    view.pet_opening = false;
                    if !view.state.config.show_desktop {
                        return false;
                    }
                    match opened {
                        Ok(pet) => {
                            view.pet = Some(pet);
                            view.sync_companion(cx);
                        }
                        Err(error) => view.state.error = Some(error.to_string()),
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep, Ok(true))
                    && let Some(handle) = handle
                {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                }
            })
            .detach();
        }
    }

    fn schedule_alerts(&mut self, cx: &mut Context<Self>) {
        let deadline = self
            .state
            .main_window_visible
            .then(|| {
                self.state
                    .pane_alerts
                    .values()
                    .filter(|alert| alert.kind == AlertKind::Finish)
                    .map(|alert| alert.started + ALERT_FINISH)
                    .chain(
                        self.state
                            .toasts
                            .items
                            .iter()
                            .map(|toast| toast.started + Duration::from_secs(5)),
                    )
                    .chain(
                        self.state
                            .toasts
                            .message
                            .iter()
                            .map(|(_, started)| *started + Duration::from_secs(5)),
                    )
                    .min()
            })
            .flatten();
        if self.alert_deadline == deadline {
            return;
        }
        self.alert_deadline = deadline;
        self.alert_timer = deadline.map(|deadline| {
            let timer = cx
                .background_executor()
                .timer(deadline.saturating_duration_since(Instant::now()));
            cx.spawn(async move |view, cx| {
                timer.await;
                let _ = view.update(cx, |view, cx| {
                    view.state.sync_toasts();
                    view.schedule_alerts(cx);
                    cx.notify();
                });
            })
        });
    }

    fn sync_status_monitor_timer(&mut self, cx: &mut Context<Self>) {
        if !self.state.status_monitor_active() {
            self.monitor_timer = None;
            return;
        }
        if self.monitor_timer.is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        self.monitor_timer = Some(cx.spawn(async move |view, cx| {
            loop {
                executor.timer(Duration::from_secs(2)).await;
                let keep_going = view
                    .update(cx, |view, cx| {
                        if !view.state.status_monitor_active() {
                            view.monitor_timer = None;
                            return false;
                        }
                        view.state.refresh_status_monitor();
                        view.send_commands();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_flights.retain(|_, flight| !flight.expired());
        self.state.prepare_startup_session();
        self.panel_ui.sync(&self.state, cx);
        self.refresh_history();
        self.refresh_history_rows();
        // Retain each open pane's input, focus and scroll through tab switches.
        // Build membership once; tab_of scans every tab for each retained pane.
        let open_panes: std::collections::HashSet<_> = self
            .state
            .tab_order()
            .iter()
            .flat_map(|tab| self.state.panes_of(tab))
            .chain(self.state.chat.selection.iter().cloned())
            .collect();
        self.panes.retain(|key, pane| {
            let keep = open_panes.contains(key);
            if !keep && matches!(key, Selection::Session { .. }) {
                if let Some(anchor) = pane.transcript.read(cx).reading_anchor() {
                    self.reading_anchors.insert(key.clone(), anchor);
                } else {
                    self.reading_anchors.remove(key);
                }
            }
            keep
        });
        let Some(tab) = self.state.active_tab() else {
            return;
        };
        let locale = self.state.locale();
        for key in self.state.panes_of(&tab) {
            let pane = self.panes.entry(key.clone()).or_insert_with(|| {
                let pane = Pane::new(&key, locale, window, cx);
                pane.transcript.update(cx, |transcript, _| {
                    transcript.restore_anchor(self.reading_anchors.remove(&key));
                });
                pane
            });
            let draft = self
                .state
                .chat
                .composers
                .get(&key)
                .map_or("", |composer| &composer.draft);
            if pane.input.read(cx).value().as_str() != draft {
                pane.input.update(cx, |input, cx| {
                    input.set_value(draft.to_owned(), window, cx)
                });
            }
            let images = self
                .state
                .chat
                .composers
                .get(&key)
                .into_iter()
                .flat_map(|draft| &draft.images);
            let mut previous = std::mem::take(&mut pane.draft_images);
            pane.draft_images = images
                .filter_map(|image| {
                    let data = image.data.as_ref()?;
                    let thumbnail = previous.remove(&image.id).unwrap_or_else(|| {
                        Arc::new(gpui_kit::Image::from_bytes(
                            if data.media_type == "image/png" {
                                ImageFormat::Png
                            } else {
                                ImageFormat::Jpeg
                            },
                            data.bytes.to_vec(),
                        ))
                    });
                    Some((image.id.clone(), thumbnail))
                })
                .collect();
            pane.answers.sync(&self.state, &key, window, cx);
            let transcript = self.state.transcript_of(&key);
            let messages = transcript
                .iter()
                .flat_map(|transcript| transcript.messages());
            let activities = transcript
                .iter()
                .flat_map(|transcript| transcript.activities());
            let shown = self.state.shown_of(&key);
            let image_statuses = self.state.message_image_statuses_in(&key);
            pane.transcript.update(cx, |view, cx| {
                view.set_cwd(shown.as_ref().map_or("", |shown| shown.cwd()));
                view.set_composer(
                    (!self.state.config.input_style.is_chat()
                        && !fork::readonly(&self.state, &key))
                    .then(|| pane.input.read(cx).focus_handle(cx)),
                );
                if transcript.is_some() {
                    view.sync(
                        messages,
                        activities,
                        |id| self.state.message_image_in(shown.as_ref()?, id)?.data,
                        locale,
                        cx,
                    );
                }
                view.sync_usage(
                    transcript.iter().flat_map(|transcript| transcript.usage()),
                    cx,
                );
                view.sync_image_status(
                    |id| image_statuses.get(id).copied().unwrap_or_default(),
                    cx,
                );
                view.remeasure_composer();
            });
        }
    }

    fn refresh_history(&mut self) {
        let sources: Vec<_> = self
            .state
            .hosts
            .listed()
            .filter_map(|slot| {
                let (_, cached) = slot.read_model.snapshot()?;
                Some((slot.host_id.clone(), cached.payload.clone()))
            })
            .collect();
        let locale = self.state.locale();
        if self.history_locale == locale
            && sources.len() == self.history_sources.len()
            && sources.iter().zip(&self.history_sources).all(
                |((host, snapshot), (old_host, old_snapshot))| {
                    host == old_host && Arc::ptr_eq(snapshot, old_snapshot)
                },
            )
        {
            return;
        }
        self.history_sources = sources;
        self.history_locale = locale;
        let mut sessions: Vec<_> = self
            .history_sources
            .iter()
            .flat_map(|(host, _)| {
                self.state
                    .snapshot(host)
                    .into_iter()
                    .flat_map(move |snapshot| {
                        snapshot.sessions.iter().map(move |session| (host, session))
                    })
            })
            .collect();
        sessions.sort_by_key(|(_, session)| std::cmp::Reverse(session.updated_ms));
        let mut projects = HashMap::new();
        let mut host_names = HashMap::new();
        for (host, _) in &self.history_sources {
            host_names.insert(host, SharedString::from(self.state.host_name(host)));
            for project in self.state.listed_projects(host) {
                projects.insert((host, project.id.as_str()), project.name.as_str());
            }
        }
        self.history = Rc::new(
            sessions
                .into_iter()
                .map(|(host, session)| {
                    let title = session_list::title(session, locale);
                    let project = session
                        .project_id
                        .as_deref()
                        .and_then(|id| projects.get(&(host, id)).copied().or(Some(id)))
                        .unwrap_or_else(|| locale.text("No project", "未关联项目"));
                    HistoryRow {
                        provider: session.address.provider,
                        selection: Selection::session(host, &session.address),
                        title: title.clone().into(),
                        source: session.source.clone(),
                        host: host.clone(),
                        host_name: host_names[host].clone(),
                        project_id: session.project_id.clone(),
                        project: project.into(),
                        search_title: title.to_lowercase(),
                        search_project: project.to_lowercase(),
                        status: session_list::status(session),
                        view_only: crate::state::sessions::viewed_only(session),
                        updated_ms: session.updated_ms,
                    }
                })
                .collect(),
        );
        self.history_filter = None;
        self.search_filter = None;
    }

    fn refresh_history_rows(&mut self) {
        use crate::state::SearchTab;
        let scope = self.state.host_scope();
        let workspace_search = self
            .state
            .quick_open
            .as_ref()
            .is_some_and(|open| open.tab == SearchTab::Workspaces);
        let workspace =
            (self.state.sidebar_workspaces || workspace_search).then(|| WorkspaceHistoryFilter {
                active: self
                    .state
                    .active_project_workspace()
                    .map(|workspace| workspace.id()),
                revision: self.state.project_workspaces_revision,
                hosts: self
                    .state
                    .used_hosts()
                    .into_iter()
                    .filter_map(|host| {
                        Some((host.known_id()?.clone(), host.name, host.status.is_none()))
                    })
                    .collect::<Vec<_>>()
                    .into(),
            });
        let sidebar = HistoryFilter {
            tab: if self.state.sidebar_workspaces {
                crate::state::SearchTab::Workspaces
            } else {
                crate::state::SearchTab::History
            },
            workspace: workspace.clone().filter(|_| self.state.sidebar_workspaces),
            query: self.state.session_query.clone(),
            project: self.state.history_focus.clone(),
            scope: scope.clone(),
            status: self.state.filter,
            preview: history::Preview::sidebar(
                &self.state,
                &self.history,
                std::time::UNIX_EPOCH
                    .elapsed()
                    .map_or(0, |elapsed| elapsed.as_millis() as i64),
            ),
        };
        if self.history_filter.as_ref() != Some(&sidebar) {
            self.sidebar_rows = Rc::new(history::rows(self, false, sidebar.preview));
            self.history_filter = Some(sidebar);
        }
        let search = self.state.quick_open.as_ref().map(|open| HistoryFilter {
            tab: open.tab,
            workspace: workspace.filter(|_| workspace_search).map(|mut workspace| {
                workspace.active = None;
                workspace
            }),
            query: open.query.clone(),
            project: open.project.clone(),
            scope,
            status: self.state.filter,
            preview: None,
        });
        if self.search_filter != search {
            self.search_rows = Rc::new(if search.is_some() {
                history::rows(self, true, None)
            } else {
                Vec::new()
            });
            self.search_filter = search;
        }
        if let Some(open) = &mut self.state.quick_open
            && !self
                .search_rows
                .get(open.selected)
                .is_some_and(history::Row::is_selectable)
        {
            open.selected = self
                .search_rows
                .iter()
                .position(history::Row::is_selectable)
                .unwrap_or(0);
        }
    }

    fn clear_history_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.history_command_index = 0;
        self.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.dispatch(DesktopAction::SetSessionQuery(String::new()), window, cx);
    }

    fn open_search(
        &mut self,
        tab: crate::state::SearchTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.quick_open.is_none() {
            self.search_return_focus = window.focused(cx);
            self.search_input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        if let Some(open) = &mut self.state.quick_open
            && open.tab != tab
        {
            open.selected = 0;
            self.search_scroll.scroll_to_item(0, ScrollStrategy::Top);
            if self.search_input.read(cx).value().starts_with(['/', '>']) {
                open.query.clear();
                self.search_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        self.dispatch(DesktopAction::OpenSearch(tab), window, cx);
        let locale = self.state.locale();
        self.search_input.update(cx, |input, cx| {
            let placeholder = match tab {
                crate::state::SearchTab::Workspaces => locale.text(
                    "Search threads, workspaces, or Hosts",
                    "搜索会话、工作区或 Host",
                ),
                crate::state::SearchTab::Commands => {
                    locale.text("Search commands or local projects", "搜索命令或本机项目")
                }
                _ => locale.text("Search threads and projects", "搜索会话和项目"),
            };
            input.set_placeholder(placeholder, window, cx);
            input.focus(window, cx);
        });
    }

    fn focus_history_project(
        &mut self,
        search: bool,
        project: Option<(HostId, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if search {
            if let Some(open) = &mut self.state.quick_open {
                open.project = project;
                open.selected = 0;
                open.additional_history_pages = 0;
            }
            self.search_scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.send_commands();
            self.refresh_history_rows();
            self.search_input
                .update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        } else {
            self.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.dispatch(DesktopAction::FocusHistory(project), window, cx);
            self.history_input
                .update(cx, |input, cx| input.focus(window, cx));
        }
    }

    fn history_commands(
        &self,
        search: bool,
        cx: &App,
    ) -> Option<Vec<crate::ui_support::sidebar::commands::Candidate>> {
        let input = if search {
            if self.state.quick_open.as_ref()?.tab != crate::state::SearchTab::History {
                return None;
            }
            &self.search_input
        } else {
            if self.state.sidebar_workspaces {
                return None;
            }
            &self.history_input
        };
        let query = input.read(cx).value();
        query
            .starts_with('/')
            .then(|| crate::ui_support::sidebar::commands::candidates(&self.state, &query))
    }

    fn choose_history_command(
        &mut self,
        search: bool,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::ui_support::sidebar::commands::Choice;
        let Some(candidate) = self
            .history_commands(search, cx)
            .and_then(|rows| rows.into_iter().nth(index))
        else {
            return;
        };
        let (query, action) = match candidate.choice {
            Choice::Complete(prefix) => (prefix, None),
            Choice::Filter(filter) => ("", Some(DesktopAction::SetFilter(filter))),
            Choice::Project(host, project) if search => {
                self.focus_history_project(true, Some((host, project)), window, cx);
                ("", None)
            }
            Choice::Project(host, project) => {
                ("", Some(DesktopAction::FocusHistory(Some((host, project)))))
            }
            Choice::Host(scope) => ("", Some(DesktopAction::SwitchHost(scope))),
        };
        let input = if search {
            self.search_command_index = 0;
            self.search_scroll.scroll_to_item(0, ScrollStrategy::Top);
            if let Some(open) = &mut self.state.quick_open {
                open.selected = 0;
            }
            &self.search_input
        } else {
            self.history_command_index = 0;
            self.history_scroll.scroll_to_item(0, ScrollStrategy::Top);
            &self.history_input
        };
        input.update(cx, |input, cx| {
            input.set_value(query, window, cx);
            input.focus(window, cx);
        });
        if let Some(action) = action {
            self.dispatch(action, window, cx);
        }
        cx.notify();
    }

    fn can_send(&self, key: &Selection) -> bool {
        composer_enabled(&self.state, key)
    }
}

fn focus_pane(
    state: &State,
    key: &Selection,
    input: &Entity<TextareaState>,
    workspace: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    // Read-only panes retain an input entity but do not render it. Its focus
    // handle has no dispatch path, so subsequent workspace keys would be lost.
    if fork::readonly(state, key) {
        workspace.focus(window, cx);
    } else {
        input.update(cx, |input, cx| input.focus(window, cx));
    }
}

fn composer_enabled(state: &State, key: &Selection) -> bool {
    state.shown_of(key).is_some_and(|shown| {
        shown.online
            && !shown.external()
            && (shown.draft.is_some()
                || shown.resumable()
                || shown.summary.is_some_and(|summary| {
                    if summary.state.closing {
                        return false;
                    }
                    if summary.state.running {
                        summary.capabilities.enqueue
                            || summary.capabilities.steer
                            || state
                                .chat
                                .composers
                                .get(key)
                                .is_some_and(|composer| composer.editing.is_some())
                    } else {
                        summary.capabilities.send || state.offer_put_aside(shown.host_id, summary)
                    }
                }))
    })
}

#[derive(Clone, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = meerkat_workspace, no_json)]
enum WorkspaceCommand {
    ToggleTabSearch,
    ToggleSidebar,
    SidebarView(bool),
    OpenFind,
    CloseFind,
    FindStep(bool),
    TabSearchStep(i32),
    TabSearchOpen,
    TabSearchClose,
    NewTab,
    ClosePane,
    ReopenTab,
    StepTab(i32),
    Tab(usize),
    PaneLeft,
    PaneRight,
    PaneUp,
    PaneDown,
    ResizeLeft,
    ResizeRight,
    ResizeUp,
    ResizeDown,
    HistoryStep(i32),
    ToggleMission,
    ToggleSettings,
    FocusHistorySearch,
    OpenSearchCenter,
    SearchSwitch,
    SearchStep(i32),
    SearchOpen,
    SearchClose,
    HistoryOpen,
    HistoryCancel,
    CloseMission,
    CloseStatusMonitorCmd,
    MissionStep(i32),
    MissionRow(i32),
    SplitRight,
    SplitDown,
    MissionOpen,
}

fn bind_workspace_keys(cx: &mut App) {
    cx.bind_keys(workspace_keybindings());
    cx.bind_keys([KeyBinding::new(
        if cfg!(target_os = "macos") {
            "cmd-a"
        } else {
            "ctrl-a"
        },
        gpui_kit::base::input::SelectAll,
        Some("ProjectPreviewText"),
    )]);
}

fn workspace_keybindings() -> Vec<KeyBinding> {
    use WorkspaceCommand::*;
    let mac = cfg!(target_os = "macos");
    let context = Some("MeerkatWorkspace");
    let bindings = [
        ("cmd-k", "ctrl-k", FocusHistorySearch),
        ("cmd-alt-1", "ctrl-alt-1", SidebarView(false)),
        ("cmd-alt-2", "ctrl-alt-2", SidebarView(true)),
        ("cmd-b", "ctrl-b", ToggleSidebar),
        ("cmd-g", "ctrl-g", FindStep(false)),
        ("cmd-shift-g", "ctrl-shift-g", FindStep(true)),
        ("cmd-shift-]", "ctrl-shift-]", StepTab(1)),
        ("cmd-shift-[", "ctrl-shift-[", StepTab(-1)),
        ("ctrl-pagedown", "ctrl-pagedown", StepTab(1)),
        ("ctrl-pageup", "ctrl-pageup", StepTab(-1)),
        ("cmd-shift-a", "ctrl-shift-a", ToggleTabSearch),
        ("cmd-f", "ctrl-f", OpenFind),
        ("cmd-p", "ctrl-p", OpenSearchCenter),
        ("cmd-,", "ctrl-,", ToggleSettings),
        ("cmd-shift-m", "ctrl-shift-m", ToggleMission),
        ("cmd-t", "ctrl-t", NewTab),
        ("cmd-d", "ctrl-d", SplitRight),
        ("cmd-shift-d", "ctrl-shift-d", SplitDown),
        ("cmd-w", "ctrl-w", ClosePane),
        ("cmd-shift-t", "ctrl-shift-t", ReopenTab),
        ("ctrl-tab", "ctrl-tab", StepTab(1)),
        ("ctrl-shift-tab", "ctrl-shift-tab", StepTab(-1)),
        ("cmd-alt-left", "ctrl-alt-left", PaneLeft),
        ("cmd-alt-right", "ctrl-alt-right", PaneRight),
        ("cmd-alt-up", "ctrl-alt-up", PaneUp),
        ("cmd-alt-down", "ctrl-alt-down", PaneDown),
        ("ctrl-cmd-left", "ctrl-alt-shift-left", ResizeLeft),
        ("ctrl-cmd-right", "ctrl-alt-shift-right", ResizeRight),
        ("ctrl-cmd-up", "ctrl-alt-shift-up", ResizeUp),
        ("ctrl-cmd-down", "ctrl-alt-shift-down", ResizeDown),
    ];
    let mut keys: Vec<_> = bindings
        .into_iter()
        .map(|(mac_key, windows_key, action)| {
            KeyBinding::new(if mac { mac_key } else { windows_key }, action, context)
        })
        .collect();
    let numbers = if mac {
        [
            "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
        ]
    } else {
        [
            "ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8",
            "ctrl-9",
        ]
    };
    keys.extend(
        numbers
            .into_iter()
            .enumerate()
            .map(|(index, key)| KeyBinding::new(key, Tab(index + 1), context)),
    );
    keys.push(KeyBinding::new("escape", CloseFind, context));
    keys.extend([
        KeyBinding::new("escape", CloseMission, Some("MeerkatMission")),
        KeyBinding::new(
            "escape",
            CloseStatusMonitorCmd,
            Some("MeerkatStatusMonitor"),
        ),
        KeyBinding::new("left", MissionStep(-1), Some("MeerkatMission")),
        KeyBinding::new("right", MissionStep(1), Some("MeerkatMission")),
        KeyBinding::new("up", MissionRow(-1), Some("MeerkatMission")),
        KeyBinding::new("down", MissionRow(1), Some("MeerkatMission")),
        KeyBinding::new("enter", MissionOpen, Some("MeerkatMission")),
        KeyBinding::new("tab", SearchSwitch, Some("MeerkatSearch")),
        KeyBinding::new("shift-tab", SearchSwitch, Some("MeerkatSearch")),
        KeyBinding::new("up", SearchStep(-1), Some("MeerkatSearch")),
        KeyBinding::new("down", SearchStep(1), Some("MeerkatSearch")),
        KeyBinding::new("escape", SearchClose, Some("MeerkatSearch")),
        KeyBinding::new("enter", HistoryOpen, Some("MeerkatHistory")),
        KeyBinding::new("escape", HistoryCancel, Some("MeerkatHistory")),
        KeyBinding::new("up", HistoryStep(-1), Some("MeerkatHistory")),
        KeyBinding::new("down", HistoryStep(1), Some("MeerkatHistory")),
    ]);
    // Match at the focused Input's depth. Parent-only bindings lose to the
    // editor's own Up/Down (which consume the keys even in a single-line field).
    keys.extend([
        KeyBinding::new("up", HistoryStep(-1), Some("MeerkatHistory > Input")),
        KeyBinding::new("down", HistoryStep(1), Some("MeerkatHistory > Input")),
        KeyBinding::new("enter", HistoryOpen, Some("MeerkatHistory > Input")),
        KeyBinding::new("escape", HistoryCancel, Some("MeerkatHistory > Input")),
        KeyBinding::new("up", SearchStep(-1), Some("MeerkatSearch > Input")),
        KeyBinding::new("down", SearchStep(1), Some("MeerkatSearch > Input")),
        KeyBinding::new("enter", SearchOpen, Some("MeerkatSearch > Input")),
        KeyBinding::new("escape", SearchClose, Some("MeerkatSearch > Input")),
    ]);
    for context in ["MeerkatTabSearch", "MeerkatTabSearch > Input"] {
        keys.extend([
            KeyBinding::new("up", TabSearchStep(-1), Some(context)),
            KeyBinding::new("down", TabSearchStep(1), Some(context)),
            KeyBinding::new("enter", TabSearchOpen, Some(context)),
            KeyBinding::new("escape", TabSearchClose, Some(context)),
        ]);
    }
    for context in ["MeerkatFind", "MeerkatFind > Input"] {
        keys.extend([
            KeyBinding::new("enter", FindStep(false), Some(context)),
            KeyBinding::new("shift-enter", FindStep(true), Some(context)),
            KeyBinding::new("escape", CloseFind, Some(context)),
        ]);
    }
    if mac {
        keys.push(KeyBinding::new(
            "ctrl-enter",
            gpui_kit::base::input::Enter {
                secondary: true,
                shift: false,
            },
            Some("MeerkatWorkspace > Input"),
        ));
    }
    keys
}

fn selection_id(key: &Selection) -> SharedString {
    match key {
        Selection::Draft(id) => format!("draft/{}", id.0).into(),
        Selection::Session { host_id, address } => format!(
            "host/{}/{:?}/{}",
            host_id.as_str(),
            address.provider,
            address.session_id
        )
        .into(),
    }
}

#[derive(Clone)]
struct PaneDrag(Selection);

struct TabDrag(Selection);

fn pane_drop_side(bounds: Bounds<Pixels>, position: Point<Pixels>) -> Side {
    let center = bounds.center();
    let x = f32::from(position.x - center.x) / f32::from(bounds.size.width).max(1.);
    let y = f32::from(position.y - center.y) / f32::from(bounds.size.height).max(1.);
    if x.abs() >= y.abs() {
        if x < 0. { Side::Left } else { Side::Right }
    } else if y < 0. {
        Side::Top
    } else {
        Side::Bottom
    }
}

fn pane_drop_region(mut bounds: Bounds<Pixels>, side: Side) -> Bounds<Pixels> {
    match side {
        Side::Left | Side::Right => {
            bounds.size.width /= 2.;
            if side == Side::Right {
                bounds.origin.x += bounds.size.width;
            }
        }
        Side::Top | Side::Bottom => {
            bounds.size.height /= 2.;
            if side == Side::Bottom {
                bounds.origin.y += bounds.size.height;
            }
        }
    }
    bounds
}

// Remember unscrolled horizontal geometry so a restored selection is revealed on
// its first layout and after a resize, without overriding wheel or trackpad input.
#[derive(Clone, Copy, Default)]
struct TabReveal {
    layout: Option<(Pixels, Pixels, Pixels, Pixels, bool)>,
}

impl TabReveal {
    fn offset(
        &mut self,
        viewport: Bounds<Pixels>,
        tab: Bounds<Pixels>,
        current: Pixels,
        max: Pixels,
        last: bool,
    ) -> Option<Pixels> {
        let layout = (
            viewport.size.width,
            tab.left() - viewport.left(),
            tab.size.width,
            max,
            last,
        );
        if self.layout.replace(layout) == Some(layout) {
            return None;
        }
        Some(tab_reveal_offset(viewport, tab, current, max, last))
    }
}

fn tab_reveal_offset(
    viewport: Bounds<Pixels>,
    tab: Bounds<Pixels>,
    current: Pixels,
    max: Pixels,
    last: bool,
) -> Pixels {
    // At the end show the trailing padding if the whole tab still fits.
    let offset = if last && tab.left() - max >= viewport.left() {
        -max
    } else if tab.size.width > viewport.size.width || tab.left() + current < viewport.left() {
        viewport.left() - tab.left()
    } else if tab.right() + current > viewport.right() {
        viewport.right() - tab.right()
    } else {
        current
    };
    offset.clamp(-max, px(0.))
}

fn tab_content_row() -> Div {
    // Size to the tabs until the fixed controls need their share of the row.
    div().relative().flex_initial().min_w_0()
}

fn tab_scroll_edges(scroll: &ScrollHandle, tab_count: usize) -> (bool, bool) {
    if tab_count == 0 {
        return (false, false);
    }
    // Skip the highlight canvas at child 0. Child bounds exclude the scroll offset.
    let viewport = scroll.bounds();
    let offset = scroll.offset().x;
    let left = scroll
        .bounds_for_item(1)
        .is_some_and(|tab| tab.left() + offset < viewport.left() - px(1.));
    let right = scroll
        .bounds_for_item(tab_count)
        .is_some_and(|tab| tab.right() + offset > viewport.right() + px(1.));
    (left, right)
}

// Unlike the pane handle's caption, a dragged tab stays under the pointer
// at the original grab offset; GPUI positions this root automatically.
#[derive(Clone)]
struct PreviewResize;
impl Render for PreviewResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct TabDragPreview {
    title: String,
    provider: Option<Provider>,
    status: Option<crate::session_list::Status>,
    pane_count: usize,
    preview: bool,
    extent: Option<Size<Pixels>>,
}

impl Render for TabDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.element(cx)
    }
}

impl TabDragPreview {
    fn element(&self, cx: &App) -> Div {
        div()
            .h(px(28.))
            .when_some(self.extent, |tab, extent| {
                tab.w(extent.width).h(extent.height)
            })
            .flex()
            .items_center()
            .rounded_md()
            .shadow_md()
            .bg(color(palette(cx).tab_active))
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .when(self.extent.is_some(), |label| label.flex_1())
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_2()
                    .pr_1()
                    .children(self.provider.map(|provider| agent_icon(provider, 14.)))
                    .when(
                        matches!(
                            self.status,
                            Some(
                                crate::session_list::Status::NeedsInput
                                    | crate::session_list::Status::ToReview
                                    | crate::session_list::Status::Running
                            )
                        ),
                        |label| {
                            label.child(div().flex_none().size(px(6.)).rounded_full().bg(
                                if self.status == Some(crate::session_list::Status::NeedsInput) {
                                    cx.theme().warning
                                } else {
                                    cx.theme().success
                                },
                            ))
                        },
                    )
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(220.))
                            .truncate()
                            .text_sm()
                            .when(self.preview, |label| label.italic())
                            .child(self.title.clone()),
                    )
                    .when(self.pane_count > 1, |label| {
                        label.child(
                            div()
                                .flex_none()
                                .h(px(16.))
                                .px(px(4.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(cx.theme().border)
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(self.pane_count.to_string()),
                        )
                    }),
            )
            .child(
                Button::new("drag-tab-close")
                    .small()
                    .ghost()
                    .icon(gpui_kit::assets::IconName::X),
            )
    }
}

struct PaneDragPreview {
    tab: TabDragPreview,
    tab_scroll: ScrollHandle,
    cursor_offset: Point<Pixels>,
}

impl PaneDragPreview {
    fn new(
        tab: TabDragPreview,
        tab_scroll: ScrollHandle,
        cursor_offset: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        // A layout drag owns this gesture; do not let a window-wide text
        // selection keep extending as the pointer crosses other transcripts.
        gpui_kit::base::TextSelection::clear(window, cx);
        cx.new(|_| Self {
            tab,
            tab_scroll,
            cursor_offset,
        })
    }
}

impl Render for PaneDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let strip = self.tab_scroll.bounds();
        let pointer = window.mouse_position();
        if strip.contains(&pointer) {
            return div().child(
                self.tab
                    .element(cx)
                    .relative()
                    .top(self.cursor_offset.y + strip.center().y - pointer.y - px(14.)),
            );
        }
        // GPUI places drag views at pointer - cursor_offset. Offset the
        // child (not the layout root) to keep the card beside the pointer.
        div().max_w(px(220.)).child(
            div()
                .relative()
                .left(self.cursor_offset.x + px(12.))
                .top(self.cursor_offset.y + px(8.))
                .max_w(px(220.))
                .px_2()
                .py_1()
                .rounded_md()
                .shadow_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_sm()
                .text_color(cx.theme().popover_foreground)
                .child(div().truncate().child(self.tab.title.clone())),
        )
    }
}

impl Conversation {
    fn workspace_command(
        &mut self,
        command: &WorkspaceCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use WorkspaceCommand::*;
        let project_files = self.state.active_project_files().is_some();
        if project_files
            && matches!(
                command,
                OpenFind
                    | FindStep(_)
                    | SplitRight
                    | SplitDown
                    | PaneLeft
                    | PaneRight
                    | PaneUp
                    | PaneDown
                    | ResizeLeft
                    | ResizeRight
                    | ResizeUp
                    | ResizeDown
            )
        {
            return;
        }
        let action = match *command {
            OpenFind => {
                if self.state.settings_open
                    || self.state.mission.is_some()
                    || self.state.quick_open.is_some()
                    || self.tab_search.open
                    || !matches!(self.state.chat.selection, Some(Selection::Session { .. }))
                {
                    return;
                }
                DesktopAction::OpenFind
            }
            CloseFind => {
                if cx.stop_active_drag(window) {
                    cx.stop_propagation();
                    return;
                }
                if self.state.find.is_some() {
                    DesktopAction::CloseFind
                } else if self.state.panel.is_some() {
                    DesktopAction::ClosePanel
                } else {
                    cx.propagate();
                    return;
                }
            }
            FindStep(back) => {
                if self.state.find.is_none() {
                    return;
                }
                DesktopAction::FindStep(back)
            }
            ToggleSidebar => {
                if self.state.settings_open || !self.state.config.show_history {
                    return;
                }
                self.sidebar_peek.reset();
                DesktopAction::ToggleSidebar
            }
            SidebarView(workspaces) => {
                if self.state.settings_open
                    || self.state.quick_open.is_some()
                    || self.tab_search.open
                {
                    return;
                }
                if !self.state.config.show_history {
                    if self.state.configuration_recovery_pending {
                        return;
                    }
                    self.dispatch(DesktopAction::SetShowHistory(true), window, cx);
                } else if self.state.sidebar_collapsed {
                    self.dispatch(DesktopAction::ToggleSidebar, window, cx);
                }
                self.select_sidebar_view(workspaces, window, cx);
                return;
            }
            ToggleTabSearch => {
                cx.stop_propagation();
                self.toggle_tab_search(window, cx);
                return;
            }
            TabSearchStep(step) => {
                cx.stop_propagation();
                self.step_tab_search(step, cx);
                return;
            }
            TabSearchOpen => {
                cx.stop_propagation();
                self.select_tab_search(window, cx);
                return;
            }
            TabSearchClose => {
                cx.stop_propagation();
                self.close_tab_search(window, cx);
                return;
            }
            FocusHistorySearch => {
                cx.stop_propagation();
                if self.state.config.show_history
                    && !project_files
                    && !self.state.settings_open
                    && self.state.quick_open.is_none()
                {
                    if self.state.history_folded() {
                        self.dispatch(DesktopAction::ToggleSidebar, window, cx);
                    }
                    self.history_input
                        .update(cx, |input, cx| input.focus(window, cx));
                } else {
                    self.open_search(crate::state::SearchTab::History, window, cx);
                }
                return;
            }
            OpenSearchCenter | SearchSwitch => {
                cx.stop_propagation();
                let tab = match (command, self.state.quick_open.as_ref().map(|open| open.tab)) {
                    (SearchSwitch, Some(crate::state::SearchTab::Recent)) => {
                        crate::state::SearchTab::History
                    }
                    (SearchSwitch, Some(crate::state::SearchTab::History)) => {
                        crate::state::SearchTab::Workspaces
                    }
                    (SearchSwitch, Some(crate::state::SearchTab::Workspaces)) => {
                        crate::state::SearchTab::Commands
                    }
                    (OpenSearchCenter, Some(tab)) => tab,
                    _ => crate::state::SearchTab::Recent,
                };
                self.open_search(tab, window, cx);
                return;
            }
            SearchClose => {
                cx.stop_propagation();
                if self.history_commands(true, cx).is_some() {
                    self.search_input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                    return;
                }
                self.dispatch(DesktopAction::CloseQuickOpen, window, cx);
                if let Some(focus) = self.search_return_focus.take() {
                    focus.focus(window, cx);
                }
                return;
            }
            SearchStep(step) => {
                cx.stop_propagation();
                if let Some(rows) = self.history_commands(true, cx) {
                    if !rows.is_empty() {
                        self.search_command_index = (self.search_command_index as i32 + step)
                            .rem_euclid(rows.len() as i32)
                            as usize;
                    }
                    cx.notify();
                    return;
                }
                let Some(open) = &mut self.state.quick_open else {
                    return;
                };
                let selected = open.selected;
                if step > 0
                    && history::step(&self.search_rows, Some(selected), step, false).is_none()
                    && history::search_has_more(self)
                {
                    self.dispatch(DesktopAction::LoadMoreHistorySearch, window, cx);
                    return;
                }
                if let Some(index) = history::step(&self.search_rows, Some(selected), step, true) {
                    if let Some(open) = &mut self.state.quick_open {
                        open.selected = index;
                    }
                    self.search_scroll
                        .scroll_to_item(index, ScrollStrategy::Nearest);
                    cx.notify();
                }
                return;
            }
            SearchOpen => {
                if self.history_commands(true, cx).is_some() {
                    self.choose_history_command(true, self.search_command_index, window, cx);
                    cx.stop_propagation();
                    return;
                }
                match self
                    .state
                    .quick_open
                    .as_ref()
                    .and_then(|open| self.search_rows.get(open.selected))
                {
                    Some(history::Row::ProjectFiles(host, project, ..)) => {
                        DesktopAction::OpenProjectFiles(host.clone(), project.clone())
                    }
                    Some(row) if let Some(index) = row.index() => {
                        DesktopAction::SelectQuickOpen(self.history[index].selection.clone(), None)
                    }
                    _ => return,
                }
            }
            HistoryCancel => {
                let command = !self.state.sidebar_workspaces
                    && self.history_input.read(cx).value().starts_with('/');
                self.clear_history_query(window, cx);
                if !command {
                    self.history_focus.focus(window, cx);
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            HistoryOpen => {
                if !self.state.sidebar_workspaces
                    && self.history_input.read(cx).value().starts_with('/')
                {
                    self.choose_history_command(false, self.history_command_index, window, cx);
                    cx.stop_propagation();
                    return;
                }
                let Some(index) = self
                    .sidebar_rows
                    .iter()
                    .filter_map(history::Row::index)
                    .find(|index| {
                        Some(&self.history[*index].selection) == self.state.chat.selection.as_ref()
                    })
                    .or_else(|| self.sidebar_rows.iter().find_map(history::Row::index))
                else {
                    return;
                };
                DesktopAction::SelectQuickOpen(self.history[index].selection.clone(), None)
            }
            ToggleMission => DesktopAction::ToggleMission,
            ToggleSettings if self.state.settings_open => DesktopAction::CloseSettings,
            ToggleSettings => DesktopAction::Settings,
            CloseMission => DesktopAction::CloseMission,
            CloseStatusMonitorCmd => DesktopAction::CloseStatusMonitor,
            MissionStep(step) => DesktopAction::MissionStep(step),
            MissionRow(delta) => DesktopAction::MissionRow {
                delta,
                columns: mission::columns(window, !self.state.history_folded()),
            },
            SplitRight => DesktopAction::NewPane(Side::Right),
            SplitDown => DesktopAction::NewPane(Side::Bottom),
            MissionOpen => {
                let Some(target) = self
                    .state
                    .mission_items()
                    .into_iter()
                    .nth(self.state.mission_index())
                else {
                    return;
                };
                DesktopAction::MissionOpen(target)
            }
            NewTab => DesktopAction::NewTab,
            ClosePane => DesktopAction::ClosePane,
            ReopenTab => DesktopAction::ReopenTab,
            StepTab(step) => DesktopAction::StepTab(step),
            Tab(index) => DesktopAction::NthTab(index),
            PaneLeft => DesktopAction::StepPane(Dir::Left),
            PaneRight => DesktopAction::StepPane(Dir::Right),
            PaneUp => DesktopAction::StepPane(Dir::Up),
            PaneDown => DesktopAction::StepPane(Dir::Down),
            ResizeLeft => DesktopAction::NudgePane(Dir::Left),
            ResizeRight => DesktopAction::NudgePane(Dir::Right),
            ResizeUp => DesktopAction::NudgePane(Dir::Up),
            ResizeDown => DesktopAction::NudgePane(Dir::Down),
            HistoryStep(step) => {
                if let Some(rows) = self.history_commands(false, cx) {
                    if !rows.is_empty() {
                        self.history_command_index = (self.history_command_index as i32 + step)
                            .rem_euclid(rows.len() as i32)
                            as usize;
                    }
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                let current = self.sidebar_rows.iter().position(|row| {
                    row.index().is_some_and(|index| {
                        Some(&self.history[index].selection) == self.state.chat.selection.as_ref()
                    })
                });
                let Some(row) = history::step(&self.sidebar_rows, current, step, false) else {
                    return;
                };
                self.history_scroll
                    .scroll_to_item(row, ScrollStrategy::Nearest);
                DesktopAction::Select(
                    self.history[self.sidebar_rows[row].index().unwrap()]
                        .selection
                        .clone(),
                )
            }
        };
        cx.stop_propagation();
        self.dispatch(action, window, cx);
    }

    fn pane_action(
        &mut self,
        key: &Selection,
        action: DesktopAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.chat.selection.as_ref() != Some(key) {
            self.state.apply(DesktopAction::SelectPane(key.clone()));
        }
        if self.state.chat.selection.as_ref() == Some(key) {
            self.dispatch(action, window, cx);
        }
    }

    fn tab_group_chip(
        &self,
        group: crate::state::TabGroup,
        count: usize,
        folded: bool,
        measured: Rc<Cell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::{
            state::{HostKey, TabGroup},
            ui_support::tabs,
        };
        use gpui_kit::{assets::IconName, component::Icon};

        let locale = self.state.locale();
        let (name, detail, icon) = match &group {
            TabGroup::Host(host) => {
                let key = self.state.host_key(host);
                let detail = self
                    .state
                    .used_hosts()
                    .into_iter()
                    .find(|used| used.key == key)
                    .map(|used| used.status.unwrap_or(used.machine))
                    .unwrap_or_default();
                let icon = match key {
                    HostKey::Local => IconName::Laptop,
                    HostKey::Remote(_) => IconName::Server,
                };
                (self.state.host_name(host), detail, Some(icon))
            }
            TabGroup::Project(host, project) => (
                tabs::project_name(&self.state, host, project),
                project.clone(),
                None,
            ),
            TabGroup::Multi => (
                locale.text("Multiple Hosts", "多主机").to_owned(),
                locale
                    .text("Tabs whose panes span Hosts", "pane 横跨多台主机的标签")
                    .to_owned(),
                Some(IconName::PanelsTopLeft),
            ),
        };
        let hint = tabs::fold_hint(locale, count, folded);
        let tooltip = if detail.is_empty() {
            format!("{name}\n{hint}")
        } else {
            format!("{name}\n{detail}\n{hint}")
        };
        let p = palette(cx);
        let foreground = color(p.on_group);
        let mut label = if icon.is_some() {
            String::new()
        } else {
            tabs::project_short(&name)
        };
        if folded {
            if !label.is_empty() {
                label.push(' ');
            }
            label.push_str(&count.to_string());
        }
        let id: SharedString = format!("tab-group/{group:?}").into();
        div()
            .id(id)
            .occlude()
            .flex_none()
            .flex()
            .items_center()
            .relative()
            .gap_1()
            .px(px(if icon.is_some() { 4. } else { 6. }))
            .h(px(if icon.is_some() { 20. } else { 18. }))
            .rounded(px(5.))
            .bg(color(p.groups[tab_groups::colour(&self.state, &group)]))
            .text_color(foreground)
            .text_sm()
            .cursor_pointer()
            .child(
                canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .children(icon.map(|icon| Icon::new(icon).size(px(13.)).text_color(foreground)))
            .when(!label.is_empty(), |chip| chip.child(label))
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.dispatch(DesktopAction::FoldTabGroup(group.clone()), window, cx);
            }))
    }

    fn tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.state.locale();
        let active_window_tab = self.state.active_window_tab();
        let active = match &active_window_tab {
            Some(WindowTab::Conversation(tab)) => Some(tab),
            _ => None,
        };
        let order = self.state.visible_window_tabs();
        let (strip_items, spans) =
            tab_groups::layout(self.state.tab_runs(), &self.state.tabs.folded);
        let reveal_index = match active_window_tab.as_ref() {
            Some(WindowTab::Conversation(tab)) => strip_items.iter().position(
                |item| matches!(item, tab_groups::Item::Tab(candidate) if candidate == tab),
            ),
            Some(WindowTab::ProjectFiles(root)) => self
                .state
                .project_file_tabs()
                .iter()
                .position(|tab| tab.path() == root)
                .map(|index| strip_items.len() + index),
            None => None,
        };
        let tab_count = strip_items.len() + self.state.project_file_tabs().len();
        let item_bounds: Vec<_> = (0..tab_count)
            .map(|_| Rc::new(Cell::new(Bounds::<Pixels>::default())))
            .collect();
        let p = palette(cx);
        let lines: Vec<_> = spans
            .into_iter()
            .map(|span| {
                (
                    item_bounds[span.first].clone(),
                    item_bounds[span.last].clone(),
                    color(p.groups[tab_groups::colour(&self.state, &span.group)]),
                )
            })
            .collect();
        let active_index = order
            .iter()
            .position(|tab| Some(tab) == active_window_tab.as_ref());
        let active_bounds = active_window_tab
            .clone()
            .zip(reveal_index.map(|i| item_bounds[i].clone()));
        let highlight = self.tab_highlight.clone();
        let highlight_scroll = self.tab_scroll.clone();
        let tab_color = color(palette(cx).tab_active);
        let idle = cx.theme().muted_foreground;
        let mut item_bounds = item_bounds;
        let file_bounds = item_bounds.split_off(strip_items.len());
        let strip_items = strip_items.into_iter().zip(item_bounds);
        let mut tab_shortcuts = (0..order.len()).map(|index| {
            if index < 8 {
                Some(WorkspaceCommand::Tab(index + 1))
            } else if index + 1 == order.len() {
                Some(WorkspaceCommand::Tab(9))
            } else {
                None
            }
        });
        let fade_scroll = self.tab_scroll.clone();
        let overflow = self.tab_overflow.get();
        let measured_overflow = self.tab_overflow.clone();
        let tab_reveal = self.tab_reveal.clone();
        let background = cx.theme().background;
        let observed = self.tab_scroll.clone();
        let owner = cx.weak_entity();
        let strip = div()
            .id("tabs")
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .relative()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, cx| {
                        let mut highlight = highlight.borrow_mut();
                        let Some((tab, measured)) = &active_bounds else {
                            *highlight = TabHighlight::default();
                            return;
                        };
                        // Keep the animation in scroll content coordinates.
                        let mut bounds = measured.get();
                        let scroll = highlight_scroll.offset().x;
                        bounds.origin.x -= scroll;
                        let mut viewport = highlight_scroll.bounds();
                        viewport.origin.x -= scroll;
                        let can_animate = window.is_visible()
                            && !cx.reduce_motion()
                            && highlight.target.as_ref().is_some_and(
                                |(previous, previous_bounds)| {
                                    previous == tab || previous_bounds.intersects(&viewport)
                                },
                            );
                        let (mut bounds, moving) =
                            highlight.sample(tab, bounds, Instant::now(), can_animate);
                        bounds.origin.x += scroll;
                        window.paint_quad(quad(
                            bounds,
                            px(6.),
                            tab_color,
                            px(0.),
                            transparent_black(),
                            BorderStyle::Solid,
                        ));
                        if moving {
                            window.request_animation_frame();
                        }
                    },
                )
                .absolute()
                // Absolute children participate in scroll bounds. Stay inside the padding.
                .left_2()
                .right_2()
                .top_1()
                .bottom_1(),
            )
            .on_drop(cx.listener(|this, drag: &PaneDrag, window, cx| {
                this.dispatch(DesktopAction::PaneToTab(drag.0.clone()), window, cx);
            }))
            .children(strip_items.map(|(item, tab_bounds)| {
                let tab = match item {
                    tab_groups::Item::Group {
                        group,
                        count,
                        folded,
                    } => {
                        return self
                            .tab_group_chip(group, count, folded, tab_bounds, cx)
                            .into_any_element();
                    }
                    tab_groups::Item::Tab(tab) => tab,
                };
                let shortcut = tab_shortcuts.next().flatten();
                let preview = self.state.is_preview(&tab);
                let tab_status = topbar::status(&self.state, &tab);
                let summary = format!(
                    "{}\n{}{}",
                    self.state.pane_title(&self.state.pane_shown(&tab)),
                    topbar::tab_detail(&self.state, &tab),
                    if preview {
                        locale.text("\nPreview · Double-click to keep", "\n预览 · 双击固定")
                    } else {
                        ""
                    }
                );
                let selected = active == Some(&tab);
                let id = selection_id(&tab);
                let close = tab.clone();
                let middle = tab.clone();
                let context_tab = tab.clone();
                let owner = cx.weak_entity();
                let reorder = tab.clone();
                let measured_bounds = tab_bounds.clone();
                let hover_bounds = tab_bounds.clone();
                let insertion_side = Rc::new(Cell::new(None));
                let hovered_side = insertion_side.clone();
                let pane_hovered_side = insertion_side.clone();
                let pane_hover_bounds = tab_bounds.clone();
                let pane_drop_bounds = tab_bounds.clone();
                let pane_drop_target = tab.clone();
                let drag_bounds = tab_bounds.clone();
                let hover_target = tab.clone();
                let drag = TabDrag(tab.clone());
                let shown = self.state.pane_shown(&tab);
                let provider = self
                    .state
                    .shown_of(&shown)
                    .and_then(|shown| shown.provider());
                let title = self.state.pane_title(&shown);
                let pane_count = self.state.panes_of(&tab).len();
                topbar::tab_surface(id, selected, cx)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(summary.clone())
                            .when_some(shortcut.as_ref(), |tip, command| {
                                tip.action(command, Some("MeerkatWorkspace"))
                            })
                            .build(window, cx)
                    })
                    .child(
                        canvas(
                            move |bounds, _, _| measured_bounds.set(bounds),
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .drag_over::<TabDrag>(move |style, drag, window, _| {
                        if drag.0 == hover_target {
                            return style;
                        }
                        let after = window.mouse_position().x >= hover_bounds.get().center().x;
                        hovered_side.set(Some(after));
                        style
                    })
                    .drag_over::<PaneDrag>(move |style, _, window, _| {
                        let after = window.mouse_position().x >= pane_hover_bounds.get().center().x;
                        pane_hovered_side.set(Some(after));
                        style
                    })
                    .on_drop(cx.listener(move |this, drag: &PaneDrag, window, cx| {
                        this.dispatch(
                            DesktopAction::PaneToTabAt {
                                pane: drag.0.clone(),
                                target: pane_drop_target.clone(),
                                after: window.mouse_position().x
                                    >= pane_drop_bounds.get().center().x,
                            },
                            window,
                            cx,
                        );
                    }))
                    .on_drop(cx.listener(move |this, drag: &TabDrag, window, cx| {
                        this.dispatch(
                            DesktopAction::ReorderTab {
                                tab: drag.0.clone(),
                                target: reorder.clone(),
                                after: window.mouse_position().x >= tab_bounds.get().center().x,
                            },
                            window,
                            cx,
                        );
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .capture_any_mouse_down(topbar::capture_tab_middle_press)
                    .on_mouse_up(
                        MouseButton::Middle,
                        cx.listener(move |view, _, window, cx| {
                            cx.stop_propagation();
                            view.dispatch(DesktopAction::CloseTab(middle.clone()), window, cx);
                        }),
                    )
                    .child(
                        topbar::tab_label()
                            .children(provider.map(|provider| agent_icon(provider, 14.)))
                            .child(
                                topbar::tab_title(title.clone(), preview),
                            )
                            .when(pane_count > 1, |label| {
                                label.child(
                                    div()
                                        .flex_none()
                                        .h(px(16.))
                                        .px(px(4.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .text_xs()
                                        .text_color(idle)
                                        .child(pane_count.to_string()),
                                )
                            })
                            .on_drag(drag, move |_, _, window, cx| {
                                gpui_kit::base::TextSelection::clear(window, cx);
                                cx.new(|_| TabDragPreview {
                                    title: title.clone(),
                                    provider,
                                    status: tab_status,
                                    pane_count,
                                    preview,
                                    extent: Some(drag_bounds.get().size),
                                })
                            })
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.dispatch(DesktopAction::ShowTab(tab.clone()), window, cx);
                                if event.click_count() == 2 {
                                    this.dispatch(DesktopAction::PinTab, window, cx);
                                }
                            })),
                    )
                    .child(
                        topbar::control_button(
                            "close",
                            locale.text("Close tab", "关闭标签"),
                            (selected && pane_count == 1).then_some(WorkspaceCommand::ClosePane),
                            cx,
                        )
                        .icon(gpui_kit::assets::IconName::X)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.dispatch(DesktopAction::CloseTab(close.clone()), window, cx);
                            },
                        )),
                    )
                    .child(
                        // Paint a straight insertion line in the gap, independently
                        // of the rounded tab border and without changing its layout.
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, cx| {
                                if !cx.has_active_drag() {
                                    return;
                                }
                                let Some(after) = insertion_side.take() else {
                                    return;
                                };
                                let x = if after {
                                    bounds.right()
                                } else {
                                    bounds.left() - px(2.)
                                };
                                window.paint_quad(quad(
                                    Bounds::new(
                                        point(x, bounds.top()),
                                        size(px(2.), bounds.size.height),
                                    ),
                                    px(0.),
                                    color(palette(cx).accent),
                                    px(0.),
                                    transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .context_menu(move |menu, _, cx| {
                        topbar::tab_menu(menu, &owner, &context_tab, cx)
                    })
                    .into_any_element()
            }))
            .children(self.state.project_file_tabs().iter().zip(file_bounds).map(|(tab, bounds)| {
                project_files::tab(
                    tab,
                    bounds,
                    tab_shortcuts.next().flatten(),
                    matches!(&active_window_tab, Some(WindowTab::ProjectFiles(path)) if path == tab.path()),
                    locale,
                    cx,
                )
            }))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        let y = bounds.center().y + px(15.);
                        for (first, last, fill) in &lines {
                            let left = first.get().left() + px(2.);
                            let right = last.get().right() - px(2.);
                            if right > left {
                                window.paint_quad(quad(
                                    Bounds::new(point(left, y), size(right - left, px(2.))),
                                    px(1.),
                                    *fill,
                                    px(0.),
                                    transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            }
                        }
                    },
                )
                .absolute()
                .left_2()
                .right_2()
                .top_1()
                .bottom_1(),
            );
        let tab_row = tab_content_row()
            .flex()
            .items_center()
            .child(
                tab_content_row().child(strip).child(
                    // Paint-only edge fades: no hitbox above the tabs and no
                    // extra children in the scrollable content bounds.
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, _| {
                            // Read this frame's geometry after scrolling, so the
                            // fade disappears immediately when the last tab fits.
                            let edges = tab_scroll_edges(&fade_scroll, tab_count);
                            for (left, visible) in [(true, edges.0), (false, edges.1)] {
                                if !visible {
                                    continue;
                                }
                                let width = px(24.).min(bounds.size.width / 2.);
                                let origin = if left {
                                    bounds.origin
                                } else {
                                    point(bounds.right() - width, bounds.top())
                                };
                                window.paint_quad(quad(
                                    Bounds::new(origin, size(width, bounds.size.height)),
                                    px(0.),
                                    linear_gradient(
                                        if left { 90. } else { 270. },
                                        linear_color_stop(background, 0.),
                                        linear_color_stop(background.opacity(0.), 1.),
                                    ),
                                    px(0.),
                                    transparent_black(),
                                    BorderStyle::Solid,
                                ));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                ),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        // Compare content against the full available width, not
                        // the viewport narrowed by the buttons themselves.
                        let needs_controls = observed.bounds().size.width + observed.max_offset().x
                            > bounds.size.width + px(1.);
                        measured_overflow.set(needs_controls);
                        // The controls change the viewport on the following layout pass.
                        // Consume the reveal only once that width has settled.
                        let mut redraw = needs_controls != overflow;
                        if !redraw
                            && let Some(index) = reveal_index
                            && let Some(tab) = observed.bounds_for_item(index + 1)
                        {
                            // The highlight canvas occupies child zero.
                            let offset = observed.offset();
                            let mut reveal = tab_reveal.get();
                            let x = reveal.offset(
                                observed.bounds(),
                                tab,
                                offset.x,
                                observed.max_offset().x,
                                index + 1 == tab_count,
                            );
                            tab_reveal.set(reveal);
                            if let Some(x) = x
                                && x != offset.x
                            {
                                observed.set_offset(point(x, offset.y));
                                redraw = true;
                            }
                        }
                        if redraw {
                            let owner = owner.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = owner.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .when(overflow, |row| {
                row.child(
                    div()
                        .id("tab-navigation-controls")
                        // Both controls stay together outside the scroll viewport;
                        // reaching an edge disables a button without moving it.
                        .occlude()
                        .flex_none()
                        .flex()
                        .items_center()
                        .pr_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children([true, false].into_iter().map(|left| {
                            let target = active_index
                                .and_then(|index| {
                                    if left {
                                        index.checked_sub(1)
                                    } else {
                                        index.checked_add(1)
                                    }
                                })
                                .and_then(|index| order.get(index))
                                .cloned();
                            topbar::control(
                                if left { "previous-tab" } else { "next-tab" },
                                if left {
                                    IconName::ChevronLeft
                                } else {
                                    IconName::ChevronRight
                                },
                                if left {
                                    locale.text("Previous tab", "上一个标签")
                                } else {
                                    locale.text("Next tab", "下一个标签")
                                },
                                Some(WorkspaceCommand::StepTab(if left { -1 } else { 1 })),
                                cx,
                            )
                            .disabled(target.is_none())
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(target) = target.clone() {
                                        this.dispatch(target.show(), window, cx);
                                    }
                                },
                            ))
                        })),
                )
            });
        // The new-tab action stays reachable even when no next tab exists.
        div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .child(tab_row)
            .child(
                div().flex_none().pr_1().child(
                    topbar::control_button(
                        "new-tab",
                        locale.text("New tab", "新建标签"),
                        Some(WorkspaceCommand::NewTab),
                        cx,
                    )
                    .icon(IconName::Plus)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.dispatch(DesktopAction::NewTab, window, cx);
                    })),
                ),
            )
    }

    fn pane_workspace(
        &self,
        tab: &Selection,
        layout: &PaneNode,
        extent: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Div {
        let panel = panel::render(self, cx);
        let expanded = panel.is_some() && self.state.preview_expanded;
        let overlay = matches!(layout, PaneNode::Split { .. }) || extent.width < px(720.);
        let preview = matches!(self.state.panel, Some(crate::state::Panel::Preview(_)));
        let popover = (panel.is_some()
            && !expanded
            && matches!(layout, PaneNode::Split { .. })
            && extent.width >= px(614.))
        .then(|| {
            self.state
                .chat
                .selection
                .as_ref()
                .map(|selected| panel_layout::popover(layout, selected, extent))
        })
        .flatten();
        let on_left = popover.as_ref().is_some_and(|layout| layout.left);
        let width = popover.as_ref().map_or_else(
            || panel_layout::width(extent.width.as_f32(), preview, self.preview_width),
            |layout| layout.width.as_f32(),
        );
        let pane_extent = if panel.is_some() && !overlay {
            size((extent.width - px(width)).max(px(0.)), extent.height)
        } else {
            extent
        };
        div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .when(!expanded, |root| {
                if let Some(popover) = &popover {
                    root.child(div().relative().size_full().overflow_hidden().children(
                        popover.panes.iter().map(|(key, bounds)| {
                            div()
                                .absolute()
                                .left(bounds.left())
                                .top(bounds.top())
                                .w(bounds.size.width)
                                .h(bounds.size.height)
                                .flex()
                                .overflow_hidden()
                                .child(self.render_pane(
                                    key,
                                    bounds.size.width < px(560.) || bounds.size.height < px(420.),
                                    cx,
                                ))
                        }),
                    ))
                } else {
                    root.child(self.pane_tree(tab, &[], layout, pane_extent, cx))
                }
            })
            .when_some(panel, |root, panel| {
                root.child(
                    div()
                        .id("details-container")
                        .occlude()
                        .relative()
                        .h_full()
                        .min_h_0()
                        .when(expanded, |panel| panel.flex_1())
                        .when(!expanded, |panel| panel.w(px(width)).flex_none())
                        .when(overlay && !expanded, |panel| {
                            panel
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .shadow_lg()
                                .when(on_left, |panel| panel.left_0())
                                .when(!on_left, |panel| panel.right_0())
                        })
                        .child(panel)
                        .when(preview && !overlay && !expanded, |panel| {
                            panel.child(
                                gpui_kit::component::resizable::resize_handle(
                                    "preview-resize",
                                    gpui_kit::Axis::Horizontal,
                                )
                                .inside(gpui_kit::component::resizable::HandleEdge::Leading)
                                .on_drag(PreviewResize, |drag, _, _, cx| cx.new(|_| drag.clone())),
                            )
                        }),
                )
            })
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<PreviewResize>, _, cx| {
                    view.preview_width = Some(
                        (event.bounds.right() - event.event.position.x)
                            .as_f32()
                            .clamp(360., (event.bounds.size.width.as_f32() - 360.).max(360.)),
                    );
                    cx.notify();
                }),
            )
    }

    fn pane_tree(
        &self,
        tab: &Selection,
        path: &[Half],
        node: &PaneNode,
        extent: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            PaneNode::Pane(key) => self
                .render_pane(key, extent.width < px(560.) || extent.height < px(420.), cx)
                .into_any_element(),
            PaneNode::Split { axis, ratio, a, b } => {
                let column = *axis == PaneAxis::Column;
                let portion = |fraction| {
                    if column {
                        size(
                            extent.width,
                            (extent.height - px(PANE_GAP)).max(px(0.)) * fraction,
                        )
                    } else {
                        size(
                            (extent.width - px(PANE_GAP)).max(px(0.)) * fraction,
                            extent.height,
                        )
                    }
                };
                let branch = |fraction| {
                    div()
                        .flex()
                        .flex_1()
                        .flex_grow(fraction)
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                };
                let first = [path, &[Half::A]].concat();
                let second = [path, &[Half::B]].concat();
                let divider = PaneDividerDrag {
                    tab: tab.clone(),
                    path: path.to_vec(),
                };
                let active_divider = divider.clone();
                let line = cx.theme().border;
                let accent = color(palette(cx).accent);
                div()
                    .id(SharedString::from(format!("pane-split/{path:?}")))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .flex()
                    .when(column, |node| node.flex_col())
                    .on_drag_move(cx.listener(
                        move |view, event: &DragMoveEvent<PaneDividerDrag>, window, cx| {
                            if event.drag(cx) == &active_divider {
                                let offset = event.event.position - event.bounds.origin;
                                let (position, extent) = if column {
                                    (offset.y, event.bounds.size.height)
                                } else {
                                    (offset.x, event.bounds.size.width)
                                };
                                let available = extent - px(PANE_GAP);
                                if available > px(0.) {
                                    let ratio = if (position - extent / 2.).abs()
                                        <= px(DIVIDER_CENTER_SNAP)
                                    {
                                        0.5
                                    } else {
                                        (position - px(PANE_GAP / 2.)) / available
                                    };
                                    view.dispatch(
                                        DesktopAction::SetPaneRatio {
                                            tab: active_divider.tab.clone(),
                                            path: active_divider.path.clone(),
                                            ratio,
                                        },
                                        window,
                                        cx,
                                    );
                                }
                            }
                        },
                    ))
                    .child(branch(*ratio).child(self.pane_tree(
                        tab,
                        &first,
                        a,
                        portion(*ratio),
                        cx,
                    )))
                    .child(
                        div()
                            .id("pane-divider")
                            .flex_none()
                            .flex()
                            .justify_center()
                            .items_center()
                            .when(column, |divider| {
                                divider
                                    .h(px(PANE_GAP))
                                    .w_full()
                                    .cursor(CursorStyle::ResizeUpDown)
                            })
                            .when(!column, |divider| {
                                divider
                                    .w(px(PANE_GAP))
                                    .h_full()
                                    .cursor(CursorStyle::ResizeLeftRight)
                            })
                            .hover(|divider| divider.bg(accent.opacity(0.18)))
                            .child(
                                div()
                                    .bg(line)
                                    .when(column, |edge| edge.w_full().h(px(1.)))
                                    .when(!column, |edge| edge.h_full().w(px(1.))),
                            )
                            .on_drag(divider, |_, _, window, cx| {
                                gpui_kit::base::TextSelection::clear(window, cx);
                                cx.new(|_| EmptyDividerPreview)
                            }),
                    )
                    .child(branch(1. - *ratio).child(self.pane_tree(
                        tab,
                        &second,
                        b,
                        portion(1. - *ratio),
                        cx,
                    )))
                    .into_any_element()
            }
        }
    }

    fn render_pane(
        &self,
        key: &Selection,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pane = &self.panes[key];
        let hover_group = SharedString::from(format!("pane-hover/{}", selection_id(key)));
        let split = self
            .state
            .active_tab()
            .is_some_and(|tab| matches!(self.state.layout_of(&tab), PaneNode::Split { .. }));
        let locale = self.state.locale();
        let selected = self.state.chat.selection.as_ref() == Some(key);
        let alert = self.state.pane_alerts.get(key);
        let title = self.state.pane_title(key);
        let select = key.clone();
        let earlier = key.clone();
        let chat_style = self.state.config.input_style.is_chat();
        let new_draft = self
            .state
            .shown_of(key)
            .and_then(|shown| shown.draft)
            .is_some_and(|draft| matches!(draft.origin, crate::state::Origin::New { .. }));
        let view = cx.weak_entity();
        let input_key = key.clone();
        let shown = self.state.shown_of(key);
        // The document composer is a transcript row. Wait for the first
        // conversation page so it never appears above the incoming history.
        let show_document_composer = !matches!(key, Selection::Session { .. })
            || shown.as_ref().is_some_and(|shown| shown.detail.is_some());
        let provider = shown.as_ref().and_then(|shown| shown.provider());
        let read_only = fork::readonly(&self.state, key);
        let action_view = cx.weak_entity();
        let action_key = key.clone();
        let pane_host_id = shown.as_ref().map(|s| s.host_id.clone());
        let action = Arc::new(move |action, window: &mut Window, cx: &mut App| {
            let _ = action_view.update(cx, |view, cx| {
                let action = match action {
                    DesktopAction::OpenUrl(url) => {
                        if let Some(host_id) = pane_host_id.as_ref()
                            && !view.state.is_local(host_id)
                            && let Some(parsed) =
                                crate::state::port_forwards::parse_loopback_url(&url)
                        {
                            DesktopAction::RequestPortForward {
                                host_id: host_id.clone(),
                                url,
                                remote_port: parsed.port,
                            }
                        } else {
                            DesktopAction::OpenUrl(url)
                        }
                    }
                    other => other,
                };
                view.pane_action(&action_key, action, window, cx);
            });
        });
        let can_fork = shown.as_ref().is_some_and(|shown| {
            shown.online
                && shown.draft.is_none()
                && shown.summary.is_some_and(|s| s.capabilities.fork)
        });
        let transcript = pane.transcript.read(cx).element(
            self.send_flights.get(key).cloned(),
            cx,
            can_fork,
            action,
            move |_, cx| {
                view.update(cx, |view, cx| {
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            reading_container().child(
                                reading_column()
                                    .flex()
                                    .flex_col()
                                    .children(progress::render(view, &input_key, cx))
                                    .children(queue::render(view, &input_key, cx)),
                            ),
                        )
                        .when(!read_only, |footer| {
                            footer.children(approval::render(view, &input_key, cx))
                        })
                        .when(
                            show_document_composer && !read_only && !chat_style,
                            |footer| footer.child(view.composer(&input_key, narrow, cx)),
                        )
                        .into_any_element()
                })
                .unwrap_or_else(|_| div().into_any_element())
            },
        );
        let menu_key = key.clone();
        let handle_bounds = pane.handle_bounds.clone();
        let drag_started = pane.handle_dragged.clone();
        let drag_reset = pane.handle_dragged.clone();
        let click_dragged = pane.handle_dragged.clone();
        let drag_title = title.clone();
        let drag_status = shown
            .as_ref()
            .and_then(|shown| shown.summary)
            .map(crate::session_list::status);
        let tab_scroll = self.tab_scroll.clone();
        let image_drop_target = key.clone();
        let drop_target = key.clone();
        let drop_bounds = pane.drop_bounds.clone();
        let measured_pane_bounds = pane.drop_bounds.clone();
        let tab_drop_bounds = drop_bounds.clone();
        let tab_drop_target = key.clone();
        let drop_preview = pane.drop_preview.clone();
        let tab_preview = drop_preview.clone();
        let pane_preview = drop_preview.clone();
        let tab_preview_target = key.clone();
        let pane_preview_target = key.clone();
        let tab_preview_view = cx.weak_entity();
        let pane_preview_view = cx.weak_entity();
        let has_earlier = self
            .state
            .transcript_of(key)
            .is_some_and(|transcript| transcript.before().is_some());
        div()
            .id(selection_id(key))
            .group(hover_group.clone())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .when(!read_only && self.can_send(key), |pane| {
                pane.on_drop(cx.listener(move |view, paths: &ExternalPaths, window, cx| {
                    if paths.paths().is_empty() || !view.can_send(&image_drop_target) {
                        return;
                    }
                    let attachments = paths
                        .paths()
                        .iter()
                        .cloned()
                        .map(crate::tray::Attachment::File)
                        .collect();
                    view.pane_action(
                        &image_drop_target,
                        DesktopAction::AttachImages(attachments),
                        window,
                        cx,
                    );
                    if let Some(pane) = view.panes.get(&image_drop_target) {
                        pane.input.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }))
            })
            .when(split || alert.is_some(), |pane| {
                pane.capture_any_mouse_down(cx.listener(
                    move |view, event: &MouseDownEvent, window, cx| {
                        if event.button != MouseButton::Left {
                            return;
                        }
                        if split && view.state.chat.selection.as_ref() != Some(&select) {
                            view.dispatch(DesktopAction::SelectPane(select.clone()), window, cx);
                        }
                        if view.state.pane_alerts.contains_key(&select) {
                            view.dispatch(
                                DesktopAction::ClearPaneAlert(select.clone()),
                                window,
                                cx,
                            );
                        }
                    },
                ))
            })
            .on_drag_move::<TabDrag>({
                let bounds = drop_bounds.clone();
                move |event, _, cx| {
                    bounds.set(Some(event.bounds));
                    let side = pane_drop_side(event.bounds, event.event.position);
                    let valid = event.bounds.contains(&event.event.position)
                        && tab_preview_view.upgrade().is_some_and(|view| {
                            view.read(cx).state.can_merge_tab(
                                &event.drag(cx).0, &tab_preview_target, side,
                            )
                        });
                    tab_preview.set(valid.then_some(side));
                }
            })
            .on_drop(cx.listener(move |this, drag: &TabDrag, window, cx| {
                if let Some(bounds) = tab_drop_bounds.get() {
                    this.dispatch(
                        DesktopAction::MergeTab {
                            tab: drag.0.clone(),
                            target: tab_drop_target.clone(),
                            side: pane_drop_side(bounds, window.mouse_position()),
                        },
                        window,
                        cx,
                    );
                }
            }))
            .on_drag_move::<PaneDrag>({
                let bounds = drop_bounds.clone();
                move |event, _, cx| {
                    bounds.set(Some(event.bounds));
                    let side = pane_drop_side(event.bounds, event.event.position);
                    let valid = event.bounds.contains(&event.event.position)
                        && pane_preview_view.upgrade().is_some_and(|view| {
                            view.read(cx).state.can_move_pane(
                                &event.drag(cx).0, &pane_preview_target, side,
                            )
                        });
                    pane_preview.set(valid.then_some(side));
                }
            })
            .on_drop(cx.listener(move |this, drag: &PaneDrag, window, cx| {
                this.dispatch(
                    DesktopAction::MovePane {
                        pane: drag.0.clone(),
                        target: drop_target.clone(),
                        side: drop_bounds.get().map_or(Side::Right, |bounds| {
                            pane_drop_side(bounds, window.mouse_position())
                        }),
                    },
                    window,
                    cx,
                );
            }))
            .when(split, |pane| {
                pane.overflow_hidden()
                    .border_t_1()
                    .border_color(if selected {
                        color(palette(cx).accent)
                    } else {
                        gpui_kit::transparent_black()
                    })
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(split && !selected, |body| body.opacity(0.65))
                    .when(has_earlier, |pane| {
                        pane.child(
                            reading_container()
                                .py_1p5()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .child(
                                    reading_column().flex().justify_center().child(
                                        Button::new("earlier")
                                            .small()
                                            .ghost()
                                            .label(locale.text("Load earlier messages", "加载更早的消息"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.pane_action(&earlier, DesktopAction::ReadEarlier, window, cx);
                                            })),
                                    ),
                                ),
                        )
                    })
                    .when(selected && self.state.find.is_some(), |panel| panel.child(topbar::find_bar(self, cx)))
                    .when(!new_draft, |panel| panel.child(transcript))
                    .when(new_draft, |panel| {
                        panel.child(
                            div()
                                .id("new-conversation")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .pt_6()
                                .child(
                                    reading_container().pb_3().child(
                                        reading_column()
                                            .flex()
                                            .flex_col()
                                            .gap_2()
                                            .child(locale.text("Ready. What would you like to do first?", "准备好了。你想先做什么？"))
                                            .child(div().text_color(cx.theme().muted_foreground).child(
                                                locale.text(
                                                    "Describe a task, or paste a problem and we'll work through it together.",
                                                    "描述任务，或贴上遇到的问题，我们一起把它解决。",
                                                ),
                                            )),
                                    ),
                                )
                                .when(!chat_style, |welcome| welcome.child(self.composer(key, narrow, cx))),
                        )
                    })
                    .when(chat_style && !read_only, |panel| {
                        panel
                            .child(self.composer(key, narrow, cx))
                    })
                    .children(fork::render(self, key, cx))
                    .when(!chat_style, |panel| {
                        panel.children(composer_bar::render(self, key, narrow, composer_bar::Placement::Footer, cx))
                    })
            )
            .when(split, |container| {
                container.child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(relative(0.5))
                        .ml(px(-18.))
                        .id("pane-handle")
                        .when(pane.menu.is_none(), |handle| {
                            handle.invisible().group_hover(hover_group, |style| style.visible())
                        })
                        .rounded(px(6.))
                        .bg(cx.theme().background.opacity(1.))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| drag_reset.set(false))
                        .on_drag(PaneDrag(key.clone()), move |_, offset, window, cx| {
                            drag_started.set(true);
                            PaneDragPreview::new(
                                TabDragPreview {
                                    title: drag_title.clone(),
                                    provider,
                                    status: drag_status,
                                    pane_count: 1,
                                    preview: false,
                                    extent: None,
                                },
                                tab_scroll.clone(),
                                offset,
                                window,
                                cx,
                            )
                        })
                        .child(
                            Button::new("pane-menu")
                                .small()
                                .outline()
                                .bg(cx.theme().secondary.opacity(1.))
                                .w(px(36.))
                                .h(px(18.))
                                .p_0()
                                .rounded(px(6.))
                                .cursor_move()
                                .text_color(cx.theme().muted_foreground)
                                .accessibility_label(locale.text("Pane menu · Drag to move", "面板菜单 · 拖动以移动"))
                                .tooltip(locale.text("Click for pane menu · Drag to move", "点击打开面板菜单 · 拖动以移动"))
                                .icon(gpui_kit::assets::IconName::GripHorizontal)
                                .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                                    cx.stop_propagation();
                                    if event.is_keyboard() || !click_dragged.get() {
                                        view.open_pane_menu(&menu_key, window, cx);
                                    }
                                })),
                        )
                        .child(canvas(move |bounds, _, _| handle_bounds.set(bounds), |_, _, _, _| {}).absolute().inset_0())
                        .when_some(pane.menu.clone(), |handle, menu| {
                            let bounds = pane.handle_bounds.get();
                            handle.child(deferred(
                                anchored()
                                    .position(point(bounds.right(), bounds.bottom() + px(4.)))
                                    .anchor(Anchor::TopRight)
                                    .snap_to_window_with_margin(px(8.))
                                    .child(menu),
                            ).with_priority(gpui_kit::base::POPUP_PRIORITY))
                        }),
                )
            })
            .when_some(alert, |pane, alert| {
                let tone = match alert.kind {
                    AlertKind::Wait => color(palette(cx).waiting),
                    AlertKind::Finish => cx.theme().success,
                    AlertKind::Fail => cx.theme().danger,
                };
                pane.child(pane_alert_overlay(alert, tone))
            })
            .child(canvas(
                move |bounds, _, _| measured_pane_bounds.set(Some(bounds)),
                move |bounds, (), window, cx| {
                    if !cx.has_active_drag() {
                        drop_preview.set(None);
                        return;
                    }
                    if let Some(side) = drop_preview.get()
                        && bounds.contains(&window.mouse_position())
                    {
                        let accent = color(palette(cx).accent);
                        let region = pane_drop_region(bounds, side);
                        window.paint_quad(quad(
                            region,
                            px(PANE_RADIUS),
                            accent.opacity(0.20),
                            px(1.),
                            accent,
                            BorderStyle::Solid,
                        ));
                        let label = match side {
                            Side::Left => "Left",
                            Side::Right => "Right",
                            Side::Top => "Above",
                            Side::Bottom => "Below",
                        };
                        let text = window.text_system().shape_line(
                            label.into(), px(18.),
                            &[TextRun {
                                len: label.len(),
                                font: window.text_style().font(),
                                color: color(palette(cx).on_accent),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }], None,
                        );
                        let text_size = size(text.width, px(24.));
                        let origin = region.center() - point(text_size.width / 2., text_size.height / 2.);
                        window.paint_quad(quad(
                            Bounds::new(origin - point(px(8.), px(3.)), text_size + size(px(16.), px(6.))),
                            px(5.), accent, px(0.), accent, BorderStyle::Solid,
                        ));
                        let _ = text.paint(origin, text_size.height, TextAlign::Left, None, window, cx);
                    }
                },
            ).absolute().inset_0())
    }

    fn open_pane_menu(&mut self, key: &Selection, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(key) else {
            return;
        };
        let focus = pane.input.read(cx).focus_handle(cx);
        let locale = self.state.locale();
        let view = cx.weak_entity();
        let close_key = key.clone();
        let menu = PopupMenu::build(window, cx, move |menu, _, _| {
            menu.action_context(focus).item(
                PopupMenuItem::new(locale.text("Close pane", "关闭面板"))
                    .action(Box::new(WorkspaceCommand::ClosePane))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |view, cx| {
                            view.pane_action(&close_key, DesktopAction::ClosePane, window, cx);
                        });
                    }),
            )
        });
        let dismiss_key = key.clone();
        let dismiss = cx.subscribe_in(&menu, window, move |view, _, _: &DismissEvent, _, cx| {
            if let Some(pane) = view.panes.get_mut(&dismiss_key) {
                pane.menu = None;
                pane.menu_dismiss = None;
            }
            cx.notify();
        });
        menu.focus_handle(cx).focus(window, cx);
        if let Some(pane) = self.panes.get_mut(key) {
            pane.menu = Some(menu);
            pane.menu_dismiss = Some(dismiss);
        }
        cx.notify();
    }

    fn composer(
        &self,
        key: &Selection,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let pane = &self.panes[key];
        let locale = self.state.locale();
        let composer = self.state.chat.composers.get(key);
        let can_send = self.can_send(key);
        let attach = key.clone();
        let paste = key.clone();
        let view = cx.weak_entity();
        let chat_style = self.state.config.input_style.is_chat();
        let slash_popup = if can_send && self.state.chat.selection.as_ref() == Some(key) {
            composer.and_then(|draft| slash_menu::render(self, key, &draft.draft, chat_style, cx))
        } else {
            None
        };
        let input_bounds = pane.input_bounds.clone();
        let has_content =
            composer.is_some_and(|draft| !draft.is_empty() || !draft.preparing.is_empty());
        let show_stop = !has_content
            && self.state.shown_of(key).is_some_and(|shown| {
                shown.online
                    && !shown.external()
                    && shown.summary.is_some_and(|summary| {
                        summary.state.running && summary.capabilities.interrupt
                    })
            });
        let target = key.clone();
        let (button_id, label, icon) = if show_stop {
            (
                "stop-turn",
                locale.text("Stop current turn", "停止当前回复"),
                Icon::default().data(br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="2"/></svg>"#),
            )
        } else {
            (
                "send",
                locale.text("Send", "发送"),
                Icon::new(IconName::ArrowUp),
            )
        };
        let action_button = Button::new(button_id)
            .small()
            .tooltip(label)
            .when(!show_stop, |button| {
                button.tooltip_with_action(
                    label,
                    &gpui_kit::base::input::Enter {
                        secondary: false,
                        shift: false,
                    },
                    Some("Input"),
                )
            })
            .accessibility_label(label)
            .disabled(
                !show_stop
                    && (!can_send
                        || composer
                            .is_none_or(|draft| draft.is_empty() || !draft.preparing.is_empty())),
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                if show_stop {
                    view.pane_action(&target, DesktopAction::InterruptAgent, window, cx);
                } else {
                    view.submit_composer(&target, window, cx);
                }
            }));
        let (inline_send, footer_actions) = if chat_style {
            let actions = div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(context_picker::picker_button(self, key, !can_send, cx))
                .child(
                    Button::new("attach-image")
                        .small()
                        .ghost()
                        .icon(IconName::Plus)
                        .tooltip(locale.text("Attach images", "添加图片"))
                        .accessibility_label(locale.text("Attach images", "添加图片"))
                        .disabled(!can_send)
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.pick_composer_images(attach.clone(), None, window, cx);
                        })),
                )
                .child(action_button.primary().icon(icon).rounded_full());
            (None, Some(actions))
        } else {
            let mut trailing = div()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(context_picker::picker_button(self, key, !can_send, cx));
            if show_stop {
                trailing = trailing.child(action_button.ghost().icon(icon));
            } else if can_send && has_content {
                trailing = trailing.child(action_button.ghost().label("Enter ↵"));
            }
            (Some(trailing), None)
        };
        reading_container()
            .id("pane-composer")
            .flex_none()
            .when(chat_style, |area| area.py_3())
            .children(
                composer_bar::render(self, key, compact, composer_bar::Placement::AboveInput, cx)
                    .map(|bar| reading_column().child(bar)),
            )
            .when(chat_style && can_send, |area| area.children(composer_bar::context_meter(self, key, cx)))
            .child(
                reading_column()
                    .relative()
                    .child(canvas(move |bounds, _, _| input_bounds.set(bounds), |_, _, _, _| {}).absolute().inset_0())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_color(cx.theme().border)
                    .bg(color(palette(cx).composer))
                    .when(chat_style, |area| {
                        area.rounded(px(20.)).border_1().p_2()
                    })
                    .when(!chat_style, |area| {
                        let focused = color(palette(cx).muted);
                        area.track_focus(&pane.input.read(cx).focus_handle(cx))
                            .border_t_1()
                            .border_b_1()
                            .border_color(color(palette(cx).border))
                            .focus(move |style| style.border_color(focused))
                            .px_2()
                            .mb(px(10.))
                    })
                    .when_some(
                        composer.and_then(|composer| composer.notice.as_ref()),
                        |area, notice| {
                            area.child(
                                div()
                                    .text_color(cx.theme().danger)
                                    .child(composer_notice(notice, locale)),
                            )
                        },
                    )
                    .when_some(
                        composer.and_then(|draft| draft.attach_error.as_ref()),
                        |area, error| {
                            area.child(
                                div()
                                    .text_color(cx.theme().danger)
                                    .child(error.text(locale)),
                            )
                        },
                    )
                    .children(context_picker::reference_chips(self, key, cx))
                    .when_some(composer, |area, draft| {
                        area.when(
                            !draft.images.is_empty() || !draft.preparing.is_empty(),
                            |area| {
                                area.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(draft.images.iter().enumerate().map(
                                            |(index, image)| {
                                                let key = key.clone();
                                                div().relative().size(px(56.)).rounded_md().overflow_hidden()
                                                    .bg(cx.theme().muted)
                                                    .when_some(pane.draft_images.get(&image.id), |tile, thumbnail| {
                                                        tile.child(img(thumbnail.clone()).size_full())
                                                    })
                                                    .child(div().absolute().top_0().right_0().child(
                                                        Button::new(SharedString::from(format!("remove-image/{}/{index}", image.id)))
                                                            .outline().icon(gpui_kit::assets::IconName::X)
                                                            .accessibility_label(locale.text("Remove image", "移除图片"))
                                                            .tooltip(locale.text("Remove image", "移除图片"))
                                                            .on_click(cx.listener(move |view, _, window, cx| {
                                                                view.pane_action(&key, DesktopAction::RemoveDraftImage(index), window, cx);
                                                            })),
                                                    ))
                                            },
                                        ))
                                        .when(!draft.preparing.is_empty(), |row| {
                                            row.child(div().text_sm().child(
                                                locale.text("Preparing images…", "正在准备图片…"),
                                            ))
                                        }),
                                )
                            },
                        )
                    })
                    .children(slash_popup)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .relative()
                            .min_h(px(28.))
                            .gap_1()
                            .when(!chat_style, |entry| {
                                entry.child(
                                    Icon::new(IconName::ChevronRight)
                                        .size(px(12.))
                                        .flex_none()
                                        .text_color(cx.theme().muted_foreground),
                                )
                            })
                            .child(
                                div().flex_1().min_w_0()
                                    .child(
                                    Textarea::new(&pane.input)
                                        .appearance(false)
                                        .on_paste(move |clipboard, window, cx| {
                                            let attachments = clipboard_attachments(clipboard);
                                            if attachments.is_empty() { return false; }
                                            view.update(cx, |view, cx| {
                                                if !view.can_send(&paste) { return false; }
                                                view.pane_action(&paste, DesktopAction::AttachImages(attachments), window, cx);
                                                true
                                            }).unwrap_or(false)
                                        }),
                                ),
                            )
                            .children(inline_send),
                    )
                    .when_some(footer_actions, |area, actions| {
                        area.child(
                            div().flex().items_end().justify_end().gap_1().py_1()
                                .border_t_1().border_color(cx.theme().border)
                                .children(
                                    composer_bar::render(self, key, compact, composer_bar::Placement::Footer, cx)
                                        .map(|bar| bar.flex_1().min_w_0().py_0()),
                                )
                                .child(actions),
                        )
                    }),
            )
    }
}

fn image_command(draft: &str) -> bool {
    let command = draft.trim();
    command.starts_with('/') && "/image".starts_with(command)
}

fn clipboard_attachments(clipboard: &ClipboardItem) -> Vec<crate::tray::Attachment> {
    use crate::tray::Attachment;
    let paths: Vec<_> = clipboard
        .entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths()),
            _ => None,
        })
        .flatten()
        .collect();
    if !paths.is_empty() {
        return if paths.iter().any(|path| crate::state::is_image_file(path)) {
            paths.into_iter().cloned().map(Attachment::File).collect()
        } else {
            Vec::new()
        };
    }
    clipboard
        .entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(Attachment::EncodedImage(image.bytes.clone())),
            _ => None,
        })
        .collect()
}

fn composer_notice(notice: &Notice, locale: Locale) -> String {
    match notice {
        Notice::Refused(failure) => failure.message.clone(),
        Notice::Changed => locale
            .text(
                "Session changed. Review and resend.",
                "会话已变更，请检查后重发。",
            )
            .into(),
        Notice::Unknown => locale
            .text(
                "Delivery unknown. Check the conversation before resending.",
                "发送结果未知，请先检查会话。",
            )
            .into(),
        Notice::Offline => locale.text("Host is offline.", "主机已离线。").into(),
    }
}

impl Conversation {
    fn title_bar(
        &self,
        right_sidebar_open: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locale = self.state.locale();
        let settings = self.state.settings_open;
        let project_browser = self
            .state
            .active_project_files()
            .filter(|_| !settings && self.state.mission.is_none())
            .and_then(|root| self.project_browsers.get(root))
            .cloned();
        // GPUI Kit puts Windows caption buttons after the title bar content row.
        let caption_width = if cfg!(windows) {
            let controls = window.window_controls();
            gpui_kit::component::TITLE_BAR_HEIGHT
                * (1 + u8::from(controls.minimize) + u8::from(controls.maximize)) as f32
        } else {
            px(0.)
        };
        let picker = project_browser
            .as_ref()
            .or(self.session_browser.as_ref())
            .filter(|_| right_sidebar_open)
            .and_then(|browser| browser.update(cx, |browser, cx| browser.titlebar_picker(cx)));
        let choosing_project =
            right_sidebar_open && project_browser.is_none() && self.session_browser.is_none();
        let sidebar = settings || !self.state.history_folded();
        let sidebar_peek = self.sidebar_peek.open && !sidebar;
        let history_sidebar = !settings && !self.state.history_folded();
        let waiting = self.state.waiting_count();
        let sidebar_label = if sidebar {
            locale.text("Collapse left sidebar", "收起左侧栏")
        } else {
            locale.text("Expand left sidebar", "展开左侧栏")
        };
        let menu_label = locale.text("App menu", "应用菜单");
        let recent_label = locale.text("Recent sessions", "最近会话");
        let mission_label = locale.text("Mission Control", "任务总览");
        // GPUI Kit reserves space for native window controls before the title bar's children.
        let titlebar_inset = if cfg!(target_os = "macos") { 80. } else { 12. }
            + if window.is_fullscreen() { 12. } else { 0. };
        let entity = cx.weak_entity();
        let appearance = self.state.config.appearance;
        let show_history = self.state.config.show_history;
        let can_toggle_history = !self.state.configuration_recovery_pending;

        let search_anchor = self.tab_search.anchor.clone();
        let lead = div()
            .id("titlebar-controls")
            // Only the buttons occlude; blank space belongs to TitleBar.
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .when(sidebar, |lead| {
                lead.w(px(history::SIDEBAR_WIDTH - titlebar_inset))
                    .pr_3()
                    .border_r_1()
                    .border_color(cx.theme().border)
            })
            .when(settings, |lead| {
                lead.when(cfg!(target_os = "macos"), |lead| lead.justify_end())
                    .child(
                        div().occlude().child(
                            Button::new("back-to-chat")
                                .small()
                                .ghost()
                                .icon(IconName::ChevronLeft)
                                .label(locale.text("Back to chat", "返回会话"))
                                .tooltip_with_action(
                                    locale.text("Back to chat", "返回会话"),
                                    &WorkspaceCommand::ToggleSettings,
                                    Some("MeerkatWorkspace"),
                                )
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.dispatch(DesktopAction::CloseSettings, window, cx);
                                })),
                        ),
                    )
            })
            .when(!settings, |lead| {
                lead.when(show_history, |lead| {
                    lead.child(
                        // Button tooltips use the button's own hover listener.
                        topbar::control_surface("sidebar-toggle-hover")
                            .on_hover(cx.listener(|view, inside, _, cx| {
                                view.hover_sidebar(true, *inside, cx)
                            }))
                            .child(
                                topbar::control_button(
                                    "sidebar-toggle",
                                    sidebar_label,
                                    Some(WorkspaceCommand::ToggleSidebar),
                                    cx,
                                )
                                .icon(if sidebar {
                                    gpui_kit::assets::IconName::PanelLeft
                                } else {
                                    gpui_kit::assets::IconName::PanelLeftDashed
                                })
                                .on_click(cx.listener(
                                    |view, _, window, cx| {
                                        view.sidebar_peek.reset();
                                        view.dispatch(DesktopAction::ToggleSidebar, window, cx);
                                    },
                                )),
                            ),
                    )
                })
                .child(
                    topbar::control_surface("app-menu-hover").child(
                        topbar::control("app-menu", IconName::Menu, menu_label, None, cx)
                            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, window, cx| {
                                let usage_view = entity.clone();
                                if let Some(view) = entity.upgrade() {
                                    let menu_entity = cx.entity();
                                    let weak = entity.clone();
                                    window
                                        .subscribe(
                                            &menu_entity,
                                            cx,
                                            move |_, _: &DismissEvent, window, cx| {
                                                let _ = weak.update(cx, |view, cx| {
                                                    if !(view.state.settings_open
                                                        && view.state.host_tab()
                                                            == crate::state::HostTab::Usage)
                                                    {
                                                        view.dispatch(
                                                            DesktopAction::CloseUsage,
                                                            window,
                                                            cx,
                                                        );
                                                    }
                                                });
                                            },
                                        )
                                        .detach();
                                    let weak = view.downgrade();
                                    window.defer(cx, move |window, cx| {
                                        let _ = weak.update(cx, |view, cx| {
                                            view.dispatch(DesktopAction::ShowUsage, window, cx);
                                        });
                                    });
                                }
                                let appearance_view = entity.clone();
                                let menu = menu
                                    .min_w(px(248.))
                                    .check_side(gpui_kit::component::Side::Right);
                                let menu = if crate::cloud_account::configured_origin().is_some() {
                                    let account_view = entity.clone();
                                    let label = entity
                                        .upgrade()
                                        .map(|view| {
                                            let account = view.read(cx).cloud_account.clone();
                                            let label = account.read(cx).menu_label(locale);
                                            window.defer(cx, move |_, cx| {
                                                account.update(cx, |account, cx| {
                                                    account.ensure_loaded(cx);
                                                });
                                            });
                                            label
                                        })
                                        .unwrap_or_else(|| locale.text("Account…", "账号…").into());
                                    menu.item(
                                        PopupMenuItem::new(label).icon(IconName::User).on_click(
                                            move |_, _, cx| {
                                                let _ = account_view.update(cx, |view, cx| {
                                                    view.cloud_account.update(cx, |account, cx| {
                                                        account.activate_entry(cx);
                                                    });
                                                });
                                            },
                                        ),
                                    )
                                    .separator()
                                } else {
                                    menu
                                };
                                menu.submenu_with_icon(
                                    Some(gpui_kit::component::Icon::new(
                                        gpui_kit::assets::IconName::Gauge,
                                    )),
                                    locale.text("Usage", "用量"),
                                    window,
                                    cx,
                                    move |menu, window, cx| {
                                        if let Some(view) = usage_view.upgrade() {
                                            let weak = usage_view.clone();
                                            let mut previous = usage_snapshot(&view.read(cx).state);
                                            cx.observe_in(
                                                &view,
                                                window,
                                                move |menu, view, window, cx| {
                                                    let next = usage_snapshot(&view.read(cx).state);
                                                    if next != previous {
                                                        previous = next;
                                                        menu.rebuild(window, cx, |menu, _, cx| {
                                                            usage_menu(menu, &weak, locale, cx)
                                                        });
                                                    }
                                                },
                                            )
                                            .detach();
                                        }
                                        usage_menu(menu, &usage_view, locale, cx)
                                    },
                                )
                                .submenu_with_icon(
                                    Some(gpui_kit::component::Icon::new(
                                        gpui_kit::assets::IconName::Sun,
                                    )),
                                    locale.text("Appearance", "外观"),
                                    window,
                                    cx,
                                    move |mut menu, _, _| {
                                        for mode in [
                                            Appearance::System,
                                            Appearance::Light,
                                            Appearance::Dark,
                                        ] {
                                            menu = menu.item(
                                                app_menu_action(
                                                    &appearance_view,
                                                    mode.label(locale),
                                                    DesktopAction::SetAppearance(mode),
                                                )
                                                .checked(mode == appearance),
                                            );
                                        }
                                        menu
                                    },
                                )
                                .item(
                                    app_menu_action(
                                        &entity,
                                        locale.text("Show sidebar", "显示侧边栏"),
                                        DesktopAction::SetShowHistory(!show_history),
                                    )
                                    .icon(IconName::PanelLeft)
                                    .checked(show_history)
                                    .disabled(!can_toggle_history),
                                )
                                .item(
                                    app_menu_action(
                                        &entity,
                                        locale.text("Status Monitor…", "状态监控…"),
                                        DesktopAction::ToggleStatusMonitor,
                                    )
                                    .icon(gpui_kit::assets::IconName::Activity),
                                )
                                .item(
                                    app_menu_action(
                                        &entity,
                                        locale.text("Settings…", "设置…"),
                                        DesktopAction::Settings,
                                    )
                                    .action(Box::new(WorkspaceCommand::ToggleSettings))
                                    .icon(gpui_kit::assets::IconName::Settings),
                                )
                            }),
                    ),
                )
            })
            .when(history_sidebar, |lead| {
                lead.child(history::sidebar_view_picker(self, cx).ml_auto())
            });
        TitleBar::new()
            .w_full()
            .h(px(40.))
            .bg(if sidebar || (cfg!(windows) && right_sidebar_open) {
                transparent_black()
            } else {
                cx.theme().background
            })
            .when(sidebar && !cfg!(windows), |bar| {
                bar.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(-titlebar_inset))
                        .w(px(history::SIDEBAR_WIDTH))
                        .bg(sidebar_fill(cx)),
                )
            })
            .when(sidebar && !cfg!(windows), |bar| {
                bar.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .left(px(history::SIDEBAR_WIDTH - titlebar_inset))
                        .bg(cx.theme().background),
                )
            })
            .border_0()
            .when(!settings && !cfg!(windows), |bar| {
                bar.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .right(px(if right_sidebar_open {
                            project_files::SIDEBAR_WIDTH
                        } else {
                            0.
                        }))
                        .left(
                            px(if sidebar { history::SIDEBAR_WIDTH } else { 0. })
                                - px(titlebar_inset),
                        )
                        .h(px(1.))
                        .bg(cx.theme().border),
                )
            })
            .child(if sidebar_peek {
                // Keep controls above the floating sidebar's shadow without
                // changing the title bar layout or moving the tabs. Native macOS
                // traffic lights already live above the GPUI content surface.
                deferred(lead).with_priority(3).into_any_element()
            } else {
                lead.into_any_element()
            })
            .when(!settings, |bar| {
                bar.child(
                    div()
                        // TitleBar's inner flex row has an automatic minimum width.
                        // Exclude tab content from that intrinsic width; flex growth
                        // assigns the space left between the fixed controls.
                        .w_0()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .pl_2()
                        .child(
                            topbar::control_surface("tab-search-trigger")
                                .relative()
                                .child(
                                    canvas(
                                        move |bounds, _, _| search_anchor.set(bounds),
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .inset_0(),
                                )
                                .child(
                                    topbar::control(
                                        "search-tabs",
                                        IconName::ChevronDown,
                                        locale.text("Search open tabs", "搜索已打开标签"),
                                        Some(WorkspaceCommand::ToggleTabSearch),
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        |view, _, window, cx| {
                                            cx.stop_propagation();
                                            view.toggle_tab_search(window, cx);
                                        },
                                    )),
                                ),
                        )
                        .child(self.tab_strip(cx)),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pr_1()
                        .when(right_sidebar_open, |controls| controls.pr_2())
                        .when(
                            crate::cloud_account::configured_origin().is_some(),
                            |controls| {
                                let account = self.cloud_account.read(cx);
                                let account_label = account.titlebar_tooltip(locale);
                                let signed_in = account.is_signed_in();
                                let avatar_image = account.avatar_image();
                                let account_button = if let Some(image) = avatar_image {
                                    topbar::control_button(
                                        "account-toggle",
                                        account_label,
                                        None,
                                        cx,
                                    )
                                    .child(
                                        div().size(px(18.)).rounded_full().overflow_hidden().child(
                                            img(image)
                                                .size_full()
                                                .rounded_full()
                                                .object_fit(ObjectFit::Cover),
                                        ),
                                    )
                                } else {
                                    topbar::control(
                                        "account-toggle",
                                        IconName::User,
                                        account_label,
                                        None,
                                        cx,
                                    )
                                };
                                controls.child(
                                    topbar::control_surface("account-surface")
                                        .relative()
                                        .child(account_button.on_click(cx.listener(
                                            |view, _, _, cx| {
                                                cx.stop_propagation();
                                                view.cloud_account.update(cx, |account, cx| {
                                                    account.activate_entry(cx);
                                                });
                                            },
                                        )))
                                        .when(signed_in, |surface| {
                                            surface.child(
                                                div()
                                                    .absolute()
                                                    .bottom(px(3.))
                                                    .right(px(3.))
                                                    .size(px(7.))
                                                    .rounded_full()
                                                    .border_1()
                                                    .border_color(cx.theme().background)
                                                    .bg(cx.theme().success),
                                            )
                                        }),
                                )
                            },
                        )
                        .child(
                            topbar::control_surface("recent-sessions-surface").child(
                                topbar::control_button(
                                    "search-toggle",
                                    recent_label,
                                    Some(WorkspaceCommand::OpenSearchCenter),
                                    cx,
                                )
                                .icon(gpui_kit::assets::IconName::Clock)
                                .on_click(cx.listener(
                                    |view, _, window, cx| {
                                        cx.stop_propagation();
                                        view.open_search(
                                            crate::state::SearchTab::Recent,
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                        )
                        .child(
                            topbar::control_surface("mission-control-surface")
                                .relative()
                                .child(
                                    topbar::control(
                                        "mission-toggle",
                                        IconName::LayoutDashboard,
                                        mission_label,
                                        Some(WorkspaceCommand::ToggleMission),
                                        cx,
                                    )
                                    .when(self.state.mission.is_some(), |button| {
                                        button.bg(cx.theme().sidebar_accent)
                                    })
                                    .when(waiting > 0, |button| {
                                        button.accessibility_label(format!(
                                            "{mission_label} ({waiting})"
                                        ))
                                    })
                                    .on_click(cx.listener(
                                        |view, _, window, cx| {
                                            cx.stop_propagation();
                                            view.dispatch(DesktopAction::ToggleMission, window, cx);
                                        },
                                    )),
                                )
                                .when(waiting > 0, |button| {
                                    let palette = palette(cx);
                                    button.child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .right_0()
                                            .px_1()
                                            .rounded_full()
                                            .text_xs()
                                            .bg(color(palette.waiting_surface))
                                            .text_color(color(palette.on_waiting_surface))
                                            .child(waiting.to_string()),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .ml_auto()
                        .pr_2()
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .when(right_sidebar_open, |header| {
                            let palette = palette(cx);
                            header
                                .w(px(project_files::SIDEBAR_WIDTH) - caption_width)
                                .pl_2()
                                .border_l_1()
                                .border_b_1()
                                .border_color(color(palette.border))
                                .bg(color(palette.sidebar))
                        })
                        .when(choosing_project, |header| {
                            header.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(locale.text("Choose a project", "选择项目")),
                            )
                        })
                        .when_some(picker, |header, picker| {
                            header.child(
                                topbar::control_surface("project-view-switch-surface")
                                    .child(picker),
                            )
                        })
                        .child(
                            topbar::control_surface("project-sidebar-surface")
                                .ml_auto()
                                .child({
                                    let label = if right_sidebar_open {
                                        locale.text("Collapse right sidebar", "收起右侧栏")
                                    } else {
                                        locale.text("Expand right sidebar", "展开右侧栏")
                                    };
                                    topbar::control_button(
                                        "project-sidebar-toggle",
                                        label,
                                        None,
                                        cx,
                                    )
                                    .icon(if right_sidebar_open {
                                        gpui_kit::assets::IconName::PanelRight
                                    } else {
                                        gpui_kit::assets::IconName::PanelRightDashed
                                    })
                                    .on_click(cx.listener(
                                        move |view, _, window, cx| {
                                            if let Some(browser) = &project_browser {
                                                browser.update(cx, |browser, cx| {
                                                    browser.sidebar_collapsed =
                                                        !browser.sidebar_collapsed;
                                                    cx.notify();
                                                });
                                                cx.notify();
                                            } else {
                                                view.dispatch(
                                                    DesktopAction::ToggleSessionSidebar,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    ))
                                }),
                        ),
                )
            })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PaneDividerDrag {
    tab: Selection,
    path: Vec<Half>,
}

struct EmptyDividerPreview;

impl Render for EmptyDividerPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

const PANE_GAP: f32 = 6.;
const PANE_RADIUS: f32 = 10.;
const PANE_ALERT_RING: f32 = 1.;
const PANE_ALERT_MARQUEE: f32 = 1.5;
const PANE_ALERT_LAP_SECONDS: f32 = 2.5;

fn pane_alert_overlay(alert: &crate::state::PaneAlert, tone: Hsla) -> impl IntoElement {
    use crate::ui_support::alert;

    let started = alert.started;
    let kind = alert.kind;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let elapsed = started.elapsed().as_secs_f32();
            let paint_ring = |window: &mut Window, opacity: f32| {
                window.paint_quad(quad(
                    bounds,
                    px(PANE_RADIUS),
                    transparent_black(),
                    px(PANE_ALERT_RING),
                    tone.opacity(opacity),
                    BorderStyle::Solid,
                ));
            };
            if kind == AlertKind::Finish {
                if elapsed >= ALERT_FINISH.as_secs_f32() {
                    return;
                }
                let phase = alert::finish_phase(elapsed);
                paint_ring(window, phase.flash * 0.55);
                if phase.line > 0. && phase.sweep > 0. {
                    window.paint_quad(fill(
                        Bounds::new(
                            bounds.origin,
                            size(bounds.size.width * phase.sweep, px(PANE_ALERT_RING)),
                        ),
                        tone.opacity(phase.line),
                    ));
                }
            } else {
                paint_ring(window, 0.5 + alert::pulse(elapsed));
                if elapsed >= alert::MARQUEE_START && !cx.reduce_motion() {
                    let rect = Bounds::from_corners(
                        point(bounds.left().as_f32(), bounds.top().as_f32()),
                        point(bounds.right().as_f32(), bounds.bottom().as_f32()),
                    );
                    let fade = ((elapsed - alert::MARQUEE_START) / 0.4).min(1.);
                    for (from, to, strength) in alert::marquee_segments(
                        rect,
                        PANE_RADIUS,
                        ((elapsed - alert::MARQUEE_START) / PANE_ALERT_LAP_SECONDS).rem_euclid(1.),
                    ) {
                        let mut segment = PathBuilder::stroke(px(PANE_ALERT_MARQUEE));
                        segment.move_to(point(px(from.x), px(from.y)));
                        segment.line_to(point(px(to.x), px(to.y)));
                        if let Ok(path) = segment.build() {
                            window.paint_path(path, tone.opacity(fade * strength));
                        }
                    }
                }
            }
            if window.is_visible() && !cx.reduce_motion() {
                window.request_animation_frame();
            }
        },
    )
    .absolute()
    .inset_0()
}

fn dialog_button(
    id: &'static str,
    label: impl Into<SharedString>,
    action: &dyn gpui_kit::Action,
) -> Button {
    let label = label.into();
    Button::new(id)
        .label(label.clone())
        .tooltip_with_action(label, action, Some("Dialog"))
}

fn app_menu_action(
    view: &WeakEntity<Conversation>,
    label: &'static str,
    action: DesktopAction,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        let _ = view.update(cx, |view, cx| view.dispatch(action.clone(), window, cx));
    })
}

type UsageMenuHost = (
    HostId,
    String,
    [Option<meerkat_protocol::view::AccountUsageView>; crate::state::USAGE_AGENTS.len()],
);

fn usage_snapshot(state: &State) -> Vec<UsageMenuHost> {
    state
        .usage_hosts()
        .into_iter()
        .map(|(id, name)| {
            let agents = crate::state::USAGE_AGENTS
                .map(|provider| state.account_usage(&id, provider).cloned());
            (id, name, agents)
        })
        .collect()
}

fn usage_menu(
    mut menu: PopupMenu,
    view: &WeakEntity<Conversation>,
    locale: Locale,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(entity) = view.upgrade() else {
        return menu;
    };
    let state = &entity.read(cx).state;
    let hosts = state.usage_hosts();
    if hosts.is_empty() {
        return menu.item(PopupMenuItem::label(
            locale.text("No Host connected", "没有已连接的主机"),
        ));
    }
    menu = menu.min_w(px(248.));
    for (index, (host, name)) in hosts.into_iter().enumerate() {
        if index > 0 {
            menu = menu.separator();
        }
        menu = menu.item(PopupMenuItem::label(name));
        for provider in crate::state::USAGE_AGENTS {
            if let Some(usage) = state
                .account_usage(&host, provider)
                .and_then(|view| view.usage.as_ref())
            {
                if usage.windows.is_empty() {
                    continue;
                }
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(agent_icon(provider, 14.))
                            .child(format!("{provider:?}"))
                    })
                    .disabled(true),
                );
                for limit in &usage.windows {
                    let left = (100. - limit.used.percent()).clamp(0., 100.);
                    let remaining = match locale {
                        Locale::Chinese => format!("剩余 {left:.0}%"),
                        Locale::English => format!("{left:.0}% left"),
                    };
                    let span = match limit.kind {
                        meerkat_protocol::view::UsageWindowKind::FiveHour => {
                            locale.text("5-hour", "5 小时")
                        }
                        meerkat_protocol::view::UsageWindowKind::Weekly => {
                            locale.text("Weekly", "每周")
                        }
                        _ => locale.text("Limit", "额度"),
                    };
                    let label = limit
                        .scope
                        .as_deref()
                        .map_or_else(|| span.to_owned(), |scope| format!("{scope} · {span}"));
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .flex()
                                .flex_1()
                                .items_center()
                                .justify_between()
                                .pl(px(22.))
                                .gap_4()
                                .child(label.clone())
                                .child(remaining.clone())
                        })
                        .disabled(true),
                    );
                }
            }
        }
        let key = state.host_key(&host);
        let view = view.clone();
        menu = menu.item(
            PopupMenuItem::new(locale.text("Usage details…", "用量详情…")).on_click(
                move |_, window, cx| {
                    let _ = view.update(cx, |view, cx| {
                        view.dispatch(
                            DesktopAction::OpenSettingsPage(crate::state::SettingsPage::Host(
                                key.clone(),
                            )),
                            window,
                            cx,
                        );
                        view.dispatch(
                            DesktopAction::SetHostTab(crate::state::HostTab::Usage),
                            window,
                            cx,
                        );
                        view.dispatch(DesktopAction::ShowUsage, window, cx);
                    });
                },
            ),
        );
    }
    menu
}

impl Render for Conversation {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.state.configuration_load_failed {
            return div()
                .size_full()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .p_6()
                .pt_12()
                .child(settings::configuration_reset(self, cx));
        }
        let project_browser = self
            .state
            .active_project_files()
            .and_then(|root| self.project_browsers.get(root))
            .cloned();
        let project_detail_visible =
            project_browser.is_some() && self.state.mission.is_none() && !self.state.settings_open;
        let show_session_sidebar =
            self.state.session_sidebar_open && !project_detail_visible && !self.state.settings_open;
        let right_sidebar_open = show_session_sidebar
            || (project_detail_visible
                && project_browser
                    .as_ref()
                    .is_some_and(|browser| !browser.read(cx).sidebar_collapsed));
        let session_sidebar = if show_session_sidebar {
            Some(project_files::session_sidebar(self, cx))
        } else {
            None
        };
        let has_sidebar = !self.state.history_folded();
        if project_browser.is_none() {
            self.sync_find(window, cx);
        }
        #[cfg(target_os = "macos")]
        crate::macos::align_gpui_traffic_lights(window, 40.);
        #[cfg(target_os = "macos")]
        crate::macos::gpui_sidebar_material(
            window,
            (self.state.settings_open || has_sidebar).then_some(history::SIDEBAR_WIDTH),
            cx.theme().mode.is_dark(),
        );
        let locale = self.state.locale();
        let status = self
            .state
            .error
            .clone()
            .or_else(|| self.state.editor_error.clone())
            .or_else(|| self.state.system_error.clone())
            .or_else(|| {
                self.state
                    .connection_error
                    .as_ref()
                    .map(|(_, error)| error.clone())
            })
            .or_else(|| crate::operation_text::local_setup(&self.state.hosts.local_setup, locale));
        let mission_open = self.state.mission.is_some() && !self.state.settings_open;
        let mission_slide =
            self.mission_slide
                .progress(f32::from(u8::from(mission_open)), window, cx);
        div()
            .size_full()
            .track_focus(&self.workspace_focus)
            .key_context("MeerkatWorkspace")
            .on_action(cx.listener(|this, command: &WorkspaceCommand, window, cx| {
                this.workspace_command(command, window, cx);
            }))
            .flex()
            .text_color(cx.theme().foreground)
            .text_sm()
            .relative()
            .flex_col()
            .child(
                div()
                    .relative()
                    .flex_none()
                    .when(
                        cfg!(windows) && (self.state.settings_open || has_sidebar),
                        |bar| {
                            bar.bg(cx.theme().background).child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .bottom_0()
                                    .left_0()
                                    .w(px(history::SIDEBAR_WIDTH))
                                    .bg(sidebar_fill(cx)),
                            )
                        },
                    )
                    .when(cfg!(windows) && right_sidebar_open, |bar| {
                        bar.bg(cx.theme().background).child(
                            div()
                                .absolute()
                                .right_0()
                                .top_0()
                                .bottom_0()
                                .w(px(project_files::SIDEBAR_WIDTH))
                                .border_b_1()
                                .border_color(color(palette(cx).border))
                                .bg(color(palette(cx).sidebar)),
                        )
                    })
                    .child(self.title_bar(right_sidebar_open, window, cx))
                    .when(cfg!(windows) && !self.state.settings_open, |bar| {
                        // The kit's content row ends before the window controls.
                        bar.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(px(if has_sidebar {
                                    history::SIDEBAR_WIDTH
                                } else {
                                    0.
                                }))
                                .right(px(if right_sidebar_open {
                                    project_files::SIDEBAR_WIDTH
                                } else {
                                    0.
                                }))
                                .h(px(1.))
                                .bg(cx.theme().border),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(
                        !self.state.history_folded() && !self.state.settings_open,
                        |root| root.child(history::sidebar(self, window, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .when(
                                !self.state.settings_open && !project_detail_visible,
                                |content| content.bg(cx.theme().background),
                            )
                            .when(
                                !self.state.settings_open && self.state.mission.is_none(),
                                |content| content.relative().child(attention::render(self, cx)),
                            )
                            .when(
                                !project_detail_visible
                                    && !self.state.settings_open
                                    && self.state.mission.is_none(),
                                |content| content.children(integration_banner::render(self, cx)),
                            )
                            .when_some(
                                match &self.state.quit {
                                    QuitFlow::Confirm { reasons } => Some(reasons),
                                    _ => None,
                                },
                                |content, reasons| {
                                    let choices = [
                                        (QuitChoice::Cancel, locale.text("Cancel", "取消")),
                                        (
                                            QuitChoice::LeaveHostRunning,
                                            locale.text(
                                                "Quit and leave Host running",
                                                "退出并保留 Host",
                                            ),
                                        ),
                                        (
                                            QuitChoice::Force,
                                            locale.text(
                                                "Cancel work and stop Host",
                                                "中止任务并停止 Host",
                                            ),
                                        ),
                                    ];
                                    content.child(
                                        div()
                                            .p_3()
                                            .border_b_1()
                                            .border_color(cx.theme().warning)
                                            .child(locale.text("The Host is busy.", "Host 正忙。"))
                                            .children(
                                                reasons
                                                    .iter()
                                                    .cloned()
                                                    .map(|reason| div().text_sm().child(reason)),
                                            )
                                            .child(div().flex().flex_wrap().gap_2().children(
                                                choices.into_iter().enumerate().map(
                                                    |(index, (choice, title))| {
                                                        Button::new(("quit-choice", index))
                                                            .outline()
                                                            .label(title)
                                                            .on_click(cx.listener(
                                                                move |view, _, window, cx| {
                                                                    view.dispatch(
                                                                        DesktopAction::QuitChoice(
                                                                            choice,
                                                                        ),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                    },
                                                ),
                                            )),
                                    )
                                },
                            )
                            .when(
                                self.state.settings_open && self.state.error.is_some(),
                                |content| {
                                    content.child(
                                        div()
                                            .p_2()
                                            .text_color(cx.theme().danger)
                                            .child(self.state.error.clone().unwrap_or_default()),
                                    )
                                },
                            )
                            .when(self.state.settings_open, |content| {
                                content.child(settings::render(self, cx))
                            })
                            .when(mission_slide < 1. && !self.state.settings_open, |content| {
                                if let Some(browser) = &project_browser {
                                    return content.when(project_detail_visible, |content| {
                                        content.child(browser.clone())
                                    });
                                }
                                content.child(
                                    div()
                                        .relative()
                                        .left(relative(-mission_slide))
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_h_0()
                                        .when_some(status, |view, text| {
                                            view.child(
                                                div()
                                                    .p_3()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(text),
                                            )
                                        })
                                        .when(
                                            self.state.config.use_local_host
                                                && crate::operation_text::local_setup_retryable(
                                                    &self.state.hosts.local_setup,
                                                ),
                                            |view| {
                                                view.child(
                                                    div().px_3().child(
                                                        Button::new("retry-local-host")
                                                            .outline()
                                                            .label(locale.text(
                                                                "Retry Host connection",
                                                                "重试连接 Host",
                                                            ))
                                                            .on_click(cx.listener(
                                                                |view, _, window, cx| {
                                                                    view.dispatch(
                                                                DesktopAction::SetupLocalHost(
                                                                    LocalSetupAction::Connect,
                                                                ),
                                                                window,
                                                                cx,
                                                            );
                                                                },
                                                            )),
                                                    ),
                                                )
                                            },
                                        )
                                        .when(self.state.hosts.local().is_none(), |view| {
                                            view.when_some(
                                                self.state.hosts.dev_command.clone(),
                                                |view, command| {
                                                    view.child(
                                                        div().px_3().text_sm().child(command),
                                                    )
                                                },
                                            )
                                        })
                                        .when_some(self.state.active_tab(), |content, tab| {
                                            content.child(
                                                self.pane_workspace(
                                                    &tab,
                                                    &self.state.layout_of(&tab),
                                                    size(
                                                        (window.viewport_size().width
                                                            - if show_session_sidebar {
                                                                px(project_files::SIDEBAR_WIDTH)
                                                            } else {
                                                                px(0.)
                                                            }
                                                            - if !self.state.history_folded() {
                                                                px(history::SIDEBAR_WIDTH)
                                                            } else {
                                                                px(0.)
                                                            })
                                                        .max(px(0.)),
                                                        window.viewport_size().height - px(40.),
                                                    ),
                                                    cx,
                                                ),
                                            )
                                        }),
                                )
                            })
                            .relative()
                            .overflow_hidden()
                            .when(
                                (mission_open || mission_slide > 0.) && !self.state.settings_open,
                                |content| {
                                    content.child(
                                        div()
                                            .absolute()
                                            .left(relative(1. - mission_slide))
                                            .top_0()
                                            .bottom_0()
                                            .w_full()
                                            .flex()
                                            .flex_col()
                                            .bg(cx.theme().background)
                                            .occlude()
                                            .child(mission::render(self, window, cx)),
                                    )
                                },
                            ),
                    )
                    .children(session_sidebar),
            )
            .when(
                self.sidebar_peek.open && self.state.history_folded() && !self.state.settings_open,
                |root| {
                    root.child(
                        deferred(
                            div()
                                .id("sidebar-peek")
                                .occlude()
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .absolute()
                                .top_0()
                                .pt(px(40.))
                                .bottom_0()
                                .left_0()
                                .w(px(history::SIDEBAR_WIDTH))
                                .shadow_lg()
                                .bg(cx.theme().sidebar)
                                .on_hover(cx.listener(|view, inside, _, cx| {
                                    view.hover_sidebar(false, *inside, cx)
                                }))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .right_3()
                                        .h(px(40.))
                                        .flex()
                                        .items_center()
                                        .child(history::sidebar_view_picker(self, cx)),
                                )
                                .child(history::sidebar(self, window, cx)),
                        )
                        .with_priority(2),
                    )
                },
            )
            .when(self.tab_search.open, |root| {
                root.child(topbar::search_panel(self, window, cx))
            })
            .when(self.state.quick_open.is_some(), |root| {
                root.child(history::center(self, cx))
            })
            .when(self.state.monitor.open, |root| {
                root.child(status_monitor::panel(self, cx))
            })
    }
}

struct Pane {
    menu: Option<Entity<PopupMenu>>,
    menu_dismiss: Option<Subscription>,
    handle_bounds: Rc<Cell<Bounds<Pixels>>>,
    input_bounds: Rc<Cell<Bounds<Pixels>>>,
    handle_dragged: Rc<Cell<bool>>,
    answers: answers::Inputs,
    input: Entity<TextareaState>,
    model_picker_focus: FocusHandle,
    draft_images: HashMap<String, Arc<gpui_kit::Image>>,
    transcript: Entity<Transcript>,
    progress: progress::Progress,
    _input_events: Subscription,
    _focus: Subscription,
    drop_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    drop_preview: Rc<Cell<Option<Side>>>,
}

impl Pane {
    fn new(
        key: &Selection,
        locale: Locale,
        window: &mut Window,
        cx: &mut Context<Conversation>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(locale.text("Message", "输入消息"))
                .auto_grow(1, 6)
                .submit_on_enter(true)
        });
        let focus_handle = input.read(cx).focus_handle(cx);
        let selection = key.clone();
        let focus = cx.on_focus(&focus_handle, window, move |this, window, cx| {
            if this.state.chat.selection.as_ref() != Some(&selection) {
                this.dispatch(DesktopAction::SelectPane(selection.clone()), window, cx);
            }
            if this.can_send(&selection) && !this.state.models_watched(&selection) {
                this.dispatch(DesktopAction::WantAgentModels, window, cx);
            }
        });
        let selection = key.clone();
        let input_events = cx.subscribe_in(
            &input,
            window,
            move |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    this.pane_action(&selection, DesktopAction::SetAgentDraft(text), window, cx);
                }
                InputEvent::PressEnter {
                    shift: false,
                    secondary,
                } => {
                    if *secondary && this.can_send(&selection) {
                        this.pane_action(&selection, DesktopAction::SteerAgentMessage, window, cx);
                    } else {
                        this.submit_composer(&selection, window, cx);
                    }
                }
                _ => {}
            },
        );
        Self {
            input,
            model_picker_focus: cx.focus_handle(),
            draft_images: HashMap::new(),
            menu: None,
            menu_dismiss: None,
            handle_bounds: Rc::default(),
            input_bounds: Rc::default(),
            handle_dragged: Rc::default(),
            transcript: cx.new(|_| Transcript::new()),
            progress: progress::Progress::default(),
            answers: answers::Inputs::default(),
            _input_events: input_events,
            _focus: focus,
            drop_bounds: Rc::default(),
            drop_preview: Rc::default(),
        }
    }
}
