//! Explicit native verification only. Timers here never run in ordinary builds/launches.
use super::*;
use meerkat_protocol::view::{Provider, SessionAddress};
use std::path::{Path, PathBuf};

pub(super) fn start(view: Entity<Conversation>, handle: AnyWindowHandle, cx: &mut App) {
    if !std::env::args().any(|arg| arg == "--self-test") {
        return;
    }
    let args: Vec<_> = std::env::args().collect();
    let directory = args
        .windows(2)
        .find(|a| a[0] == "--capture-dir")
        .map(|a| PathBuf::from(&a[1]))
        .expect("--capture-dir required for self-test");
    std::fs::create_dir_all(&directory).expect("capture directory");
    let restored = args.iter().any(|arg| arg == "--self-test-restart");
    cx.spawn(async move |cx| {
        let mut step = 0;
        let mut paused_frame = None;
        let mut deadline = Instant::now() + Duration::from_secs(15);
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            assert!(
                Instant::now() < deadline,
                "GPUI self-test timed out at step {step}"
            );
            let advanced = handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |view, cx| {
                        advance(
                            step,
                            restored,
                            &directory,
                            &mut paused_frame,
                            view,
                            window,
                            cx,
                        )
                    })
                })
                .expect("self-test window exists");
            if advanced {
                if step == 23 {
                    break;
                }
                step += 1;
                deadline = Instant::now() + Duration::from_secs(15);
            }
        }
    })
    .detach();
}

fn capture(window: &Window, directory: &Path, file: &str) {
    let image = window
        .render_to_image()
        .expect("GPUI rendered scene capture");
    let logical = window.viewport_size();
    let scale = window.scale_factor();
    let expected = (
        (f32::from(logical.width) * scale).round() as u32,
        (f32::from(logical.height) * scale).round() as u32,
    );
    assert_eq!(
        image.dimensions(),
        expected,
        "{file}: native display dimensions"
    );
    image
        .save(directory.join(file))
        .expect("save native screenshot");
    println!(
        "CHECK display {file}: native_scale={scale}, logical={}x{}, physical={}x{}",
        f32::from(logical.width),
        f32::from(logical.height),
        image.width(),
        image.height()
    );
}

fn selection(view: &Conversation, provider: Provider, id: &str) -> Selection {
    Selection::session(
        view.state.hosts.local_id().expect("local Host connected"),
        &SessionAddress::new(provider, id).expect("fixture session"),
    )
}

fn ready(view: &Conversation, id: &str) -> bool {
    view.state.shown().is_some_and(|shown| {
        shown.address.is_some_and(|a| a.session_id == id)
            && shown.detail.is_some_and(|detail| !detail.reading)
    })
}

fn advance(
    step: usize,
    restored: bool,
    directory: &Path,
    paused_frame: &mut Option<usize>,
    view: &mut Conversation,
    window: &mut Window,
    cx: &mut Context<Conversation>,
) -> bool {
    match step {
        0 => {
            #[cfg(target_os = "macos")]
            crate::macos::verify_dock(false);
            let targets = diagnostic_positions();
            if restored {
                let (handle, pet_view) = view.pet.as_ref().expect("companion");
                let pet = handle
                    .update(cx, |_, window, cx| {
                        pet_view.read(cx).capture_placement(window)
                    })
                    .unwrap();
                if !at_position(placement::capture(window).as_ref(), &targets.0)
                    || !at_position(pet.as_ref(), &targets.1)
                {
                    return false;
                }
                assert!(at_position(
                    view.state.config.main_window_position.as_ref(),
                    &targets.0
                ));
                assert!(at_position(
                    view.state.config.desktop_position.as_ref(),
                    &targets.1
                ));
                println!("CHECK desktop position restored across launch");
                println!("CHECK main window position restored across launch");
            }
            placement::restore(window, &targets.0, cx);
            let pet_position = targets.1;
            let (handle, pet_view) = view.pet.as_ref().expect("companion");
            handle
                .update(cx, |_, window, cx| {
                    pet_view
                        .read(cx)
                        .restore_placement(window, &pet_position, cx)
                })
                .unwrap();
        }
        1 => {
            // Native restoration is deferred to release GPUI's App borrow. Observe the
            // next event-loop turn before saving positions or destroying the pet window.
            let targets = diagnostic_positions();
            let (handle, pet_view) = view.pet.as_ref().expect("companion");
            let main = placement::capture(window);
            let pet = handle
                .update(cx, |_, window, cx| {
                    pet_view.read(cx).capture_placement(window)
                })
                .unwrap();
            if !at_position(main.as_ref(), &targets.0) || !at_position(pet.as_ref(), &targets.1) {
                return false;
            }
            let actual_main = placement::capture(window).expect("main placement");
            let actual_pet = handle
                .update(cx, |_, window, cx| {
                    pet_view.read(cx).capture_placement(window)
                })
                .unwrap()
                .expect("pet placement");
            view.dispatch(
                DesktopAction::WindowMoved(meerkat::positions::WindowKind::Main, actual_main),
                window,
                cx,
            );
            view.dispatch(
                DesktopAction::WindowMoved(meerkat::positions::WindowKind::Desktop, actual_pet),
                window,
                cx,
            );
            view.dispatch(DesktopAction::ToggleDesktop, window, cx);
            assert!(view.pet.is_none());
            println!("CHECK hidden companion window removed; no animation task remains");
        }
        2 => {
            assert_eq!(
                meerkat::animation::next_wake(Duration::ZERO, &view.state.config),
                None
            );
            view.dispatch(DesktopAction::Settings, window, cx);
            view.dispatch(DesktopAction::ToggleDesktopAnimation, window, cx);
            view.dispatch(DesktopAction::ToggleDesktop, window, cx);
        }
        3 => {
            assert!(view.state.settings_open);
            assert!(window.is_visible());
            let (_, pet) = view.pet.as_ref().expect("visible companion");
            assert!(
                !pet.read(cx).diagnostic_scheduled(),
                "paused pet has no animation wake"
            );
            *paused_frame = Some(pet.read(cx).diagnostic_frame());
            println!(
                "CHECK paused companion frame={}",
                pet.read(cx).diagnostic_frame()
            );
            window.minimize_window();
        }
        4 => {
            if window.is_visible() || window.is_window_active() {
                return false;
            }
            println!("CHECK minimized Settings window is hidden and inactive");
            view.dispatch(DesktopAction::Settings, window, cx);
        }
        5 => {
            if !window.is_visible() || !window.is_window_active() {
                println!(
                    "Waiting for Settings: visible={} active={}",
                    window.is_visible(),
                    window.is_window_active()
                );
                return false;
            }
            let (_, pet) = view.pet.as_ref().expect("companion");
            assert_eq!(
                Some(pet.read(cx).diagnostic_frame()),
                *paused_frame,
                "paused companion frame stays unchanged"
            );
            capture(window, directory, "settings.png");
            view.dispatch(DesktopAction::ToggleDesktopAnimation, window, cx);
            view.dispatch(
                DesktopAction::SetTrayStatus(meerkat::config::Status::Working),
                window,
                cx,
            );
            println!("CHECK repeated Settings restores focus; paused companion schedules no wakes");
        }
        6 => {
            let (handle, pet) = view.pet.as_ref().expect("companion");
            assert!(
                pet.read(cx).diagnostic_scheduled(),
                "resumed companion schedules animation"
            );
            handle
                .update(cx, |_, window, _| capture(window, directory, "desktop.png"))
                .unwrap();
            #[cfg(target_os = "macos")]
            {
                crate::macos::verify_dock(true);
                crate::macos::request_dock_quit();
            }
            #[cfg(not(target_os = "macos"))]
            view.dispatch(DesktopAction::CloseWindows, window, cx);
        }
        7 => {
            assert!(!view.state.settings_open && view.state.config.show_desktop);
            assert!(view.pet.is_some());
            #[cfg(target_os = "macos")]
            crate::macos::verify_dock(false);
            view.dispatch(DesktopAction::OpenChat, window, cx);
            println!("CHECK Dock quit closes operation window and preserves companion");
        }
        8 => capture(window, directory, "chat-empty.png"),
        9 => {
            let Some(host) = view.state.hosts.local_id() else {
                return false;
            };
            let Some(snapshot) = view.state.snapshot(host) else {
                return false;
            };
            if snapshot.sessions.len() != 2 {
                return false;
            }
            for (provider, id) in [
                (Provider::Codex, "verify-codex"),
                (Provider::Claude, "verify-claude"),
            ] {
                assert!(
                    snapshot
                        .sessions
                        .iter()
                        .any(|s| s.address.provider == provider && s.address.session_id == id)
                );
            }
            let key = selection(view, Provider::Codex, "verify-codex");
            view.dispatch(DesktopAction::Select(key), window, cx);
        }
        10 => {
            if !ready(view, "verify-codex") {
                return false;
            }
            assert_eq!(view.state.transcript().unwrap().messages().count(), 2);
            capture(window, directory, "chat-messages.png");
            capture(window, directory, "chat-codex-history.png");
            println!("CHECK Codex fixture history loaded through child Host");
        }
        11 => {
            let key = selection(view, Provider::Claude, "verify-claude");
            view.dispatch(DesktopAction::Select(key), window, cx);
        }
        12 => {
            if !ready(view, "verify-claude") {
                return false;
            }
            assert_eq!(view.state.transcript().unwrap().messages().count(), 2);
            capture(window, directory, "chat-claude-history.png");
            println!("CHECK Claude fixture history loaded through child Host");
        }
        13 => {
            // A restart has already restored the split workspace; do not add a third pane.
            if view.state.panes_of(&view.state.active_tab().unwrap()).len() == 1 {
                let pane = selection(view, Provider::Codex, "verify-codex");
                view.dispatch(
                    DesktopAction::SplitPane {
                        pane,
                        side: Side::Right,
                    },
                    window,
                    cx,
                );
            }
        }
        14 => {
            let tab = view.state.active_tab().unwrap();
            assert_eq!(view.state.panes_of(&tab).len(), 2);
            for (provider, id) in [
                (Provider::Codex, "verify-codex"),
                (Provider::Claude, "verify-claude"),
            ] {
                if view
                    .state
                    .transcript_of(&selection(view, provider, id))
                    .is_none()
                {
                    return false;
                }
            }
            capture(window, directory, "chat-panes.png");
        }
        15 => {
            let pane = selection(view, Provider::Claude, "verify-claude");
            assert!(view.state.on_screen(&pane));
            let host = view.state.hosts.local_id().unwrap().clone();
            view.state.pane_alerts.insert(
                pane,
                crate::state::PaneAlert {
                    kind: crate::state::AlertKind::Fail,
                    notice: (host, "verify-alert".into()),
                    seq: 1,
                    started: Instant::now() - Duration::from_secs(3),
                },
            );
            cx.notify();
        }
        16 => {
            assert_eq!(view.state.pane_alerts.len(), 1);
            capture(window, directory, "chat-pane-alert.png");
        }
        17 => {
            view.dispatch(DesktopAction::ToggleMission, window, cx);
            assert!(view.state.mission.is_some());
            let cards = view.state.mission_cards();
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].panes.len(), 2);
        }
        18 => capture(window, directory, "mission-control.png"),
        19 => {
            view.dispatch(DesktopAction::CloseMission, window, cx);
            assert!(view.state.mission.is_none());
        }
        20 => {
            window.minimize_window();
        }
        21 => {
            if window.is_visible() || window.is_window_active() {
                return false;
            }
            view.dispatch(DesktopAction::OpenChat, window, cx);
        }
        22 => {
            if !window.is_visible() || !window.is_window_active() {
                return false;
            }
            view.state.flush();
            assert_eq!(
                meerkat::config::Config::load(&view.state.config_path).unwrap(),
                view.state.config
            );
            assert!(
                !view
                    .state
                    .config_path
                    .with_file_name("conversations.json")
                    .exists()
            );
            println!("CHECK GPUI workspace, configuration and window placement persisted");
            view.dispatch(DesktopAction::CloseChat, window, cx);
        }
        23 => {
            #[cfg(target_os = "macos")]
            crate::macos::verify_dock(false);
            println!(
                "SELF_TEST_PASS renderer=gpui static_tray=true config={}",
                view.state.config_path.display()
            );
            view.dispatch(DesktopAction::Quit, window, cx);
        }
        _ => unreachable!(),
    }
    true
}

/// These are independent of whatever configuration the window observer saved, so a
/// no-op native move cannot make the restart check pass with the old positions.
fn diagnostic_positions() -> (
    meerkat::positions::WindowPosition,
    meerkat::positions::WindowPosition,
) {
    let monitors = crate::monitors::available();
    // The work-area origin is reachable even when the main window fills a small screen.
    // A fixed nonzero offset could be clamped by native restoration and never match.
    let origin = meerkat::positions::WindowPosition {
        monitor: monitors.first().expect("display").id.clone(),
        offset: [0., 0.],
    };
    let pet = meerkat::positions::WindowPosition {
        offset: [32., 48.],
        ..origin.clone()
    };
    (origin, pet)
}

fn at_position(
    actual: Option<&meerkat::positions::WindowPosition>,
    expected: &meerkat::positions::WindowPosition,
) -> bool {
    actual.is_some_and(|actual| {
        actual.monitor == expected.monitor
            && actual
                .offset
                .iter()
                .zip(expected.offset)
                .all(|(actual, expected)| (actual - expected).abs() <= 1.)
    })
}
