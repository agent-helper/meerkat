use meerkat::positions::{Monitor, WindowPosition, capture, fit, restore};

fn monitor(id: &str, origin: [f32; 2], size: [f32; 2], scale: f32) -> Monitor {
    Monitor {
        id: id.into(),
        origin,
        size,
        scale,
    }
}

#[test]
fn position_survives_monitor_rearrangement_and_dpi_change() {
    let old = monitor("external", [-2560., 0.], [2560., 1440.], 2.);
    let saved = capture([-2360., 200.], &[old]).unwrap();
    assert_eq!(saved.offset, [100., 100.]);
    let new = monitor("external", [1920., -900.], [1920., 1080.], 1.5);
    assert_eq!(restore(&saved, [380., 350.], &[new]), Some([2070., -750.]));
}

#[test]
fn missing_monitor_and_smaller_work_area_keep_whole_window_visible() {
    let saved = WindowPosition {
        monitor: "removed".into(),
        offset: [1800., 900.],
    };
    let main = monitor("main", [0., 25.], [1280., 775.], 1.);
    assert_eq!(restore(&saved, [380., 350.], &[main]), Some([900., 450.]));
}

#[test]
fn negative_monitor_origins_are_valid_and_no_monitors_is_safe() {
    let left = monitor("left", [-1920., -1080.], [1920., 1080.], 1.);
    let saved = capture([-1800., -980.], std::slice::from_ref(&left)).unwrap();
    assert_eq!(
        restore(&saved, [128., 128.], &[left]),
        Some([-1800., -980.])
    );
    assert_eq!(capture([0., 0.], &[]), None);
    assert_eq!(restore(&saved, [128., 128.], &[]), None);
    assert_eq!(fit([2400., 1300.], Some(&saved), &[]), [2400., 1300.]);
}

#[test]
fn positions_roundtrip_independently_and_old_config_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    std::fs::write(&path, r#"{"position":[321,456]}"#).unwrap();
    let mut config = meerkat::config::Config::load(&path).unwrap();
    assert_eq!(config.position, [321., 456.]);
    assert!(config.desktop_position.is_none());
    assert!(config.settings_position.is_none());
    config.desktop_position = Some(WindowPosition {
        monitor: "main".into(),
        offset: [10., 20.],
    });
    config.settings_position = Some(WindowPosition {
        monitor: "other".into(),
        offset: [50., 60.],
    });
    config.save(&path).unwrap();
    assert_eq!(meerkat::config::Config::load(&path).unwrap(), config);
    config.settings_position.as_mut().unwrap().offset[0] = f32::NAN;
    assert!(config.validate().is_err());
}

#[test]
fn main_window_size_roundtrips_and_rejects_degenerate_sizes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    let mut config = meerkat::config::Config::default();
    assert!(config.main_window_size.is_none());
    config.main_window_size = Some([1400., 900.]);
    config.save(&path).unwrap();
    assert_eq!(meerkat::config::Config::load(&path).unwrap(), config);
    for size in [[0., 900.], [1400., f32::INFINITY]] {
        config.main_window_size = Some(size);
        assert!(config.validate().is_err());
    }
}

#[test]
fn fit_shrinks_to_the_work_area_restore_would_choose_in_logical_points() {
    let laptop = monitor("laptop", [0., 25.], [1470., 919.], 1.);
    let hidpi = monitor("hidpi", [1470., 0.], [2560., 1400.], 2.);
    let monitors = [laptop, hidpi];
    let on = |id: &str| WindowPosition {
        monitor: id.into(),
        offset: [0., 0.],
    };
    assert_eq!(fit([1280., 800.], None, &monitors), [1280., 800.]);
    assert_eq!(fit([2400., 1300.], None, &monitors), [1470., 919.]);
    assert_eq!(
        fit([2400., 1300.], Some(&on("hidpi")), &monitors),
        [1280., 700.]
    );
    // A monitor that disappeared falls back to the first one, as restore does.
    assert_eq!(
        fit([2400., 1300.], Some(&on("removed")), &monitors),
        [1470., 919.]
    );
}
