use meerkat::custom_sprite::{Playback, Sprite, Timeline};
use std::time::Duration;

#[test]
fn timeline_respects_frame_delays_and_stops_after_one_play() {
    let timeline = Timeline::new([40, 100]).unwrap();
    let at = |ms, playback| timeline.sample(Duration::from_millis(ms), playback);
    assert_eq!(at(39, Playback::Loop), (0, Some(Duration::from_millis(1))));
    assert_eq!(
        at(40, Playback::Loop),
        (1, Some(Duration::from_millis(100)))
    );
    assert_eq!(
        at(140, Playback::Loop),
        (0, Some(Duration::from_millis(40)))
    );
    assert_eq!(at(140, Playback::Once), (0, None));
}

#[test]
fn numbered_sequence_keeps_transparency_after_save_and_load() {
    let dir = tempfile::tempdir().unwrap();
    let second = dir.path().join("pose10.png");
    let first = dir.path().join("pose2.png");
    for (path, red) in [(&second, 200), (&first, 100)] {
        let mut pixels = image::RgbaImage::from_pixel(4, 2, image::Rgba([red, 0, 0, 128]));
        pixels.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        pixels.save(path).unwrap();
    }
    let sprite = Sprite::import(vec![second, first]).unwrap();
    let path = dir.path().join("sprite");
    sprite.save(&path).unwrap();
    let loaded = Sprite::load(&path).unwrap();
    assert_eq!(loaded.frames().len(), 2);
    assert_eq!(loaded.frames()[0].get_pixel(128, 128).0, [100, 0, 0, 128]);
    assert_eq!(loaded.frames()[1].get_pixel(128, 128).0, [200, 0, 0, 128]);
    assert_eq!(loaded.frames()[0].get_pixel(128, 0).0[3], 0);
}

#[test]
#[ignore = "set MEERKAT_TEST_APNG to the Wikimedia bouncing beach ball sample"]
fn imports_downloaded_apng_with_alpha() {
    let path = std::env::var_os("MEERKAT_TEST_APNG").expect("path to the downloaded APNG");
    let sprite = Sprite::import(vec![path.into()]).unwrap();
    assert!(sprite.frames().len() > 1);
    assert_ne!(sprite.frames()[0], sprite.frames()[1]);
    assert!(sprite.frames().iter().all(|frame| {
        frame.pixels().any(|pixel| pixel[3] == 0) && frame.pixels().any(|pixel| pixel[3] == 255)
    }));
    assert!(
        sprite
            .frames()
            .iter()
            .any(|frame| { frame.pixels().any(|pixel| (1..255).contains(&pixel[3])) })
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("installed");
    sprite.save(&path).unwrap();
    let saved = Sprite::load(&path).unwrap();
    assert_eq!(sprite.frames(), saved.frames());
    let elapsed = Duration::from_millis(173);
    assert_eq!(
        sprite.timeline().sample(elapsed, Playback::Loop),
        saved.timeline().sample(elapsed, Playback::Loop)
    );
    println!(
        "Decoded and reloaded {} transparent APNG frames",
        saved.frames().len()
    );
}

#[test]
fn gif_import_keeps_transparent_pixels_and_frame_delays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("animation.gif");
    let frames = [(2, 40), (3, 120)].map(|(x, delay)| {
        let mut rgba = image::RgbaImage::new(8, 8);
        rgba.put_pixel(x, 4, image::Rgba([0, 255, 0, 255]));
        image::Frame::from_parts(rgba, 0, 0, image::Delay::from_numer_denom_ms(delay, 1))
    });
    {
        let mut encoder =
            image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        encoder.encode_frames(frames).unwrap();
    }
    let sprite = Sprite::import(vec![path]).unwrap();
    assert_eq!(sprite.frames().len(), 2);
    assert_ne!(sprite.frames()[0], sprite.frames()[1]);
    assert_eq!(sprite.frames()[0].get_pixel(0, 0).0[3], 0);
    assert_eq!(
        sprite
            .timeline()
            .sample(Duration::from_millis(40), Playback::Loop),
        (1, Some(Duration::from_millis(120)))
    );
}
