//! Import and store a bounded, normalized desktop sprite.
use image::{
    AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, Limits, RgbaImage,
    codecs::{gif::GifDecoder, png::PngDecoder},
    imageops::{self, FilterType},
};
use meerkat_presentation::paths::display_path;
use std::{
    fs::{self, File},
    io::{self, BufReader, Cursor, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

pub const SIZE: u32 = 256;
pub const MAX_FRAMES: usize = 120;
pub const SEQUENCE_FPS: u32 = 15;
const FRAME_BYTES: usize = (SIZE * SIZE * 4) as usize;
const INPUT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SOURCE_PIXELS: u64 = 64 * 1024 * 1024;
const MIN_DELAY: u32 = 20;
const MAX_DELAY: u32 = 60_000;
const MAGIC: &[u8; 8] = b"MKSPRT01";
const FILE_SUFFIX: &str = ".rgba";

pub fn storage_dir(config: &Path) -> PathBuf {
    config.with_file_name("desktop-sprites")
}

pub fn asset_path(config: &Path, id: &str) -> Option<PathBuf> {
    (id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| storage_dir(config).join(format!("{id}{FILE_SUFFIX}")))
}

pub fn prune_assets(config: &Path, active: &str) {
    let Ok(entries) = fs::read_dir(storage_dir(config)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(FILE_SUFFIX))
            && id != active
            && asset_path(config, id).is_some()
            && let Err(error) = fs::remove_file(entry.path())
        {
            log::warn!(
                "Cannot remove unused desktop sprite {}: {error}",
                entry.path().display()
            );
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Playback {
    #[default]
    Loop,
    Once,
}

#[derive(Clone, Debug)]
pub struct Timeline {
    ends_ms: Vec<u32>,
}

impl Timeline {
    pub fn new(delays: impl IntoIterator<Item = u32>) -> Result<Self, String> {
        let mut ends_ms = Vec::new();
        let mut end = 0;
        for delay in delays {
            if !(MIN_DELAY..=MAX_DELAY).contains(&delay) || ends_ms.len() == MAX_FRAMES {
                return Err("Invalid sprite frame timing or count".into());
            }
            end += delay;
            ends_ms.push(end);
        }
        if ends_ms.is_empty() {
            return Err("The sprite has no frames".into());
        }
        Ok(Self { ends_ms })
    }

    pub fn sample(&self, elapsed: Duration, playback: Playback) -> (usize, Option<Duration>) {
        let total = Duration::from_millis(u64::from(*self.ends_ms.last().unwrap()));
        if self.ends_ms.len() == 1 || (playback == Playback::Once && elapsed >= total) {
            return (0, None);
        }
        let time = Duration::from_nanos((elapsed.as_nanos() % total.as_nanos()) as u64);
        let index = self
            .ends_ms
            .partition_point(|&end| u128::from(end) <= time.as_millis());
        (
            index,
            Some(Duration::from_millis(u64::from(self.ends_ms[index])) - time),
        )
    }
}

#[derive(Debug)]
pub struct Sprite {
    frames: Vec<RgbaImage>,
    timeline: Timeline,
    sequence: bool,
}

impl Sprite {
    pub fn import(mut paths: Vec<PathBuf>) -> Result<Self, String> {
        if paths.is_empty() || paths.len() > MAX_FRAMES {
            return Err(format!("Select between 1 and {MAX_FRAMES} frames"));
        }
        let sequence = paths.len() > 1;
        if sequence {
            let mut numbered = paths
                .into_iter()
                .map(|path| {
                    let number = path.file_stem().and_then(|s| s.to_str()).and_then(|stem| {
                        let start = stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
                        stem[start..].parse::<u64>().ok()
                    });
                    number
                        .map(|number| (number, path))
                        .ok_or("PNG sequence names must end in a frame number")
                })
                .collect::<Result<Vec<_>, _>>()?;
            numbered.sort_unstable_by_key(|(number, _)| *number);
            if numbered.windows(2).any(|pair| pair[0].0 == pair[1].0) {
                return Err("The PNG sequence contains duplicate frame numbers".into());
            }
            paths = numbered.into_iter().map(|(_, path)| path).collect();
        }
        let mut frames = Vec::new();
        let mut delays = Vec::new();
        let mut canvas = None;
        let mut budget = INPUT_BYTES;
        let mut pixels = 0;
        let mut add_frame = |frame: RgbaImage, delay| {
            if frames.len() == MAX_FRAMES {
                return Err(format!("The sprite exceeds {MAX_FRAMES} frames"));
            }
            let dimensions = frame.dimensions();
            if *canvas.get_or_insert(dimensions) != dimensions {
                return Err("All PNG sequence frames must use the same canvas size".into());
            }
            pixels += u64::from(dimensions.0) * u64::from(dimensions.1);
            if pixels > MAX_SOURCE_PIXELS {
                return Err(
                    "The sprite exceeds the decoded pixel limit; resize the source frames".into(),
                );
            }
            frames.push(normalize(frame));
            delays.push(delay);
            Ok(())
        };
        for path in paths {
            let access_error = |e: io::Error| format!("{}: {e}", display_path(&path));
            if !fs::metadata(&path).map_err(access_error)?.is_file() {
                return Err("Select image files".into());
            }
            let file = File::open(&path).map_err(access_error)?;
            let mut bytes = Vec::new();
            file.take(budget + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > budget {
                return Err("The source files exceed 32 MiB".into());
            }
            budget -= bytes.len() as u64;
            let mut limits = Limits::default();
            limits.max_image_width = Some(2048);
            limits.max_image_height = Some(2048);
            limits.max_alloc = Some(96 * 1024 * 1024);
            let error = |e: image::ImageError| format!("{}: {e}", display_path(&path));
            match image::guess_format(&bytes) {
                Ok(ImageFormat::Png) => {
                    let decoder =
                        PngDecoder::with_limits(Cursor::new(bytes), limits).map_err(error)?;
                    if decoder.is_apng().map_err(error)? {
                        if sequence {
                            return Err(
                                "Select one animation file or a sequence of still PNG frames"
                                    .into(),
                            );
                        }
                        for frame in decoder.apng().map_err(error)?.into_frames() {
                            let (pixels, delay) = unpack(frame.map_err(error)?);
                            add_frame(pixels, delay)?;
                        }
                    } else {
                        let frame = DynamicImage::from_decoder(decoder)
                            .map_err(error)?
                            .into_rgba8();
                        add_frame(frame, 1000 / SEQUENCE_FPS)?;
                    }
                }
                Ok(ImageFormat::Gif) if !sequence => {
                    let mut decoder = GifDecoder::new(Cursor::new(bytes)).map_err(error)?;
                    decoder.set_limits(limits).map_err(error)?;
                    for frame in decoder.into_frames() {
                        let (pixels, delay) = unpack(frame.map_err(error)?);
                        add_frame(pixels, delay)?;
                    }
                }
                _ => return Err("Choose a PNG, APNG, GIF, or a numbered PNG sequence".into()),
            }
        }
        if frames
            .iter()
            .all(|frame| frame.pixels().all(|pixel| pixel[3] == 0))
        {
            return Err("The sprite is fully transparent".into());
        }
        let mut sprite = Self {
            frames,
            timeline: Timeline::new(delays)?,
            sequence,
        };
        if sequence {
            sprite.set_sequence_fps(SEQUENCE_FPS);
        }
        Ok(sprite)
    }

    pub fn frames(&self) -> &[RgbaImage] {
        &self.frames
    }

    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    pub fn is_sequence(&self) -> bool {
        self.sequence
    }

    pub fn id(&self) -> String {
        use std::fmt::Write as _;
        let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
        hash.update(MAGIC);
        for (&end, frame) in self.timeline.ends_ms.iter().zip(&self.frames) {
            hash.update(&end.to_le_bytes());
            hash.update(frame.as_raw());
        }
        let mut id = String::with_capacity(64);
        for byte in hash.finish().as_ref() {
            write!(id, "{byte:02x}").expect("writing to a String");
        }
        id
    }

    pub fn set_sequence_fps(&mut self, fps: u32) {
        if self.sequence {
            let fps = fps.clamp(1, 30);
            self.timeline = Timeline::new(
                (0..self.frames.len() as u32).map(|i| (i + 1) * 1000 / fps - i * 1000 / fps),
            )
            .expect("validated frame count and frame rate");
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(MAGIC)?;
        staged.write_all(&(self.frames.len() as u32).to_le_bytes())?;
        let mut previous = 0;
        for (&end, frame) in self.timeline.ends_ms.iter().zip(&self.frames) {
            staged.write_all(&(end - previous).to_le_bytes())?;
            staged.write_all(frame.as_raw())?;
            previous = end;
        }
        staged.as_file().sync_all()?;
        staged.persist(path)?;
        #[cfg(unix)]
        if let Err(error) = File::open(parent).and_then(|directory| directory.sync_all()) {
            log::warn!(
                "The desktop sprite was saved, but its directory could not be synced: {error}"
            );
        }
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let mut magic = [0; 8];
        reader.read_exact(&mut magic)?;
        let count = read_number(&mut reader)? as usize;
        if &magic != MAGIC
            || !(1..=MAX_FRAMES).contains(&count)
            || len != (12 + count * (4 + FRAME_BYTES)) as u64
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid desktop sprite file",
            ));
        }
        let mut delays = Vec::with_capacity(count);
        let mut frames = Vec::with_capacity(count);
        for _ in 0..count {
            delays.push(read_number(&mut reader)?);
            let mut pixels = vec![0; FRAME_BYTES];
            reader.read_exact(&mut pixels)?;
            frames.push(RgbaImage::from_raw(SIZE, SIZE, pixels).unwrap());
        }
        let timeline =
            Timeline::new(delays).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        Ok(Self {
            frames,
            timeline,
            sequence: false,
        })
    }
}

fn unpack(frame: Frame) -> (RgbaImage, u32) {
    let (numer, denom) = frame.delay().numer_denom_ms();
    let ms = (f64::from(numer) / f64::from(denom)).round() as u32;
    (frame.into_buffer(), ms.clamp(MIN_DELAY, MAX_DELAY))
}

fn normalize(frame: RgbaImage) -> RgbaImage {
    let (width, height) = frame.dimensions();
    let longest = width.max(height);
    let scaled = |n: u32| (n * SIZE / longest).max(1);
    if (width, height) == (SIZE, SIZE) {
        return frame;
    }
    let (target_width, target_height) = (scaled(width), scaled(height));
    let resized = if (width, height) == (target_width, target_height) {
        frame
    } else {
        // Filter associated RGB so fully transparent source pixels cannot tint the edge.
        let associated = image::Rgba32FImage::from_fn(width, height, |x, y| {
            let [r, g, b, a] = frame.get_pixel(x, y).0.map(|n| f32::from(n) / 255.0);
            image::Rgba([r * a, g * a, b * a, a])
        });
        let scaled = imageops::resize(
            &associated,
            target_width,
            target_height,
            FilterType::Triangle,
        );
        RgbaImage::from_fn(target_width, target_height, |x, y| {
            let [r, g, b, a] = scaled.get_pixel(x, y).0;
            let to_byte = |n: f32| (n * 255.0).round() as u8;
            if a > 0.0 {
                image::Rgba([to_byte(r / a), to_byte(g / a), to_byte(b / a), to_byte(a)])
            } else {
                image::Rgba([0; 4])
            }
        })
    };
    let mut canvas = RgbaImage::new(SIZE, SIZE);
    imageops::replace(
        &mut canvas,
        &resized,
        i64::from((SIZE - resized.width()) / 2),
        i64::from((SIZE - resized.height()) / 2),
    );
    canvas
}

fn read_number(reader: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}
