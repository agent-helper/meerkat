Runtime meerkat sentry assets — updated 2026-11-27 (sky-watching revision).

sentry-atlas.png: 6400x256 RGBA; 25 columns x 1 row, each cell 256x256.
All eyes stay open; blinking was removed at the user's request.
Lower body, forepaws, hindfeet and tail stay pixel-locked to keys/key-00.png;
left poses mirror only the upper head/neck region above y=190 (at 384px).

Frame map (25 frames):
  0       : Front portrait (used only by sentry_portrait, never played in Sentry loop)
  1..=3   : Front -> UpCenter transition (unused in Sentry loop)
  4       : UpCenter (looking straight up at the sky, central hub)
  5..=7   : UpCenter -> UpRight transition
  8       : UpRight (scanning upper-right sky)
  9..=10  : UpCenter -> TiltRight transition
  11      : TiltRight (curious head-cock right)
  12..=14 : UpCenter -> UpLeft transition (upper-region mirrored)
  15      : UpLeft (scanning upper-left sky)
  16..=17 : UpCenter -> TiltLeft transition (upper-region mirrored)
  18      : TiltLeft (curious head-cock left)
  19..=20 : UpRight -> SideRight transition
  21      : SideRight (brief horizon glance right)
  22..=23 : UpLeft -> SideLeft transition (upper-region mirrored)
  24      : SideLeft (brief horizon glance left)

Sources and rebuild:
- source-sky-watch.png: transparent 2x2 keyframe sheet (Front, UpCenter,
  UpRight, TiltRight) derived from keys/key-00.png.
- source-anatomy-v2.png + keys/key-{00,05}.png: fixed lower body and
  horizon-glance poses.
- Rebuild: `python3 desktop/assets/desktop-sentry/build_sky_watch.py`
  (uses only Python stdlib + ffmpeg; fold-verified piecewise-affine landmark
  warping with premultiplied alpha interpolation).

Runtime timing is in desktop/src/animation.rs (`Sentry`):
- Starts immediately in a sky-watching pose (`UpCenter` / `UpLeft` / `UpRight`)
  and never shows the front-facing pose (`0..4`) during sentry duty.
- Spends ~75–85% of sentry duty scanning the sky (`UpLeft <-> UpCenter <-> UpRight`)
  with brisk 0.48–2.2s holds and continuous sky sweeps.
- Mixes in occasional curious head-cocks (`UpCenter <-> TiltLeft/TiltRight`) and
  brief horizon dips (`UpLeft <-> SideLeft`, `UpRight <-> SideRight`).
- Transitions take ~100–300ms with ease-out snappy curves. `Sentry::next_delay`
  sleeps through static holds and wakes at frame rate only during motion.
- Hidden, paused, and reduced-motion states freeze all animation channels.
