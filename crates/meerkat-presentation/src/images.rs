//! Conversation images: previewing PNG/JPEG/GIF bytes, shrinking them before they are sent
//! to an agent, and making thumbnails for the phone. Images live in memory only.

use std::io::Cursor;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage, RgbaImage};

/// Most images one message carries.
pub const MAX_COUNT: usize = 4;
/// Longest edge, in pixels, of an image sent from the desktop.
pub const MAX_EDGE: u32 = 2000;
/// Largest size, in bytes, of one image sent from the desktop: Claude Code's own byte
/// budget (2.1.310). It re-encodes a larger image as a JPEG before sending and saves that
/// copy, whose id then differs from the one shown (see
/// `docs/archive/verification/2026-10-26-image-send-limits.md`).
pub const MAX_BYTES: usize = 512_000;
/// Longest edge, in pixels, of a phone thumbnail.
pub const THUMBNAIL_EDGE: u32 = 1024;
/// Longest a thumbnail with transparent areas may be as PNG; a longer one is a JPEG laid on
/// white instead.
const THUMBNAIL_PNG_BYTES: usize = 512_000;

/// JPEG qualities tried in turn when an image must be re-encoded to fit `MAX_BYTES`.
const JPEG_QUALITIES: [u8; 3] = [85, 75, 60];
const THUMBNAIL_QUALITY: u8 = 80;

/// One image of a conversation. `data` is `None` when the image cannot be shown
/// (an unsupported format, or unreadable bytes); `id` still identifies it.
#[derive(Clone, Debug)]
pub struct Image {
    /// First 8 bytes of the SHA-256 of the image bytes, base64url without padding.
    pub id: String,
    pub data: Option<ImageData>,
}

/// A previewable image with the size read from its header, as shown: turned by its EXIF
/// orientation.
#[derive(Clone, Debug)]
pub struct ImageData {
    /// MIME type of the original image.
    pub media_type: &'static str,
    pub bytes: Arc<[u8]>,
    pub width: u32,
    pub height: u32,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.data.is_some() == other.data.is_some()
    }
}

impl Eq for Image {}

impl Image {
    /// The image in `bytes`, judged by its header. An unsupported format, or
    /// a header that cannot be read, gives an image without `data`.
    pub fn from_bytes(bytes: Arc<[u8]>) -> Image {
        let id = hash(&bytes);
        let data = media_type(&bytes).and_then(|media_type| {
            let (width, height) = dimensions(&bytes).ok()?;
            Some(ImageData {
                media_type,
                bytes,
                width,
                height,
            })
        });
        Image { id, data }
    }

    /// An image that cannot be shown, identified by the hash of `key`.
    pub fn unavailable(key: &[u8]) -> Image {
        Image {
            id: hash(key),
            data: None,
        }
    }
}

/// Why `prepare` refused an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    /// Not a PNG or JPEG.
    Unsupported,
    /// A PNG or JPEG that cannot be decoded (or, in theory, that no size fits in
    /// `MAX_BYTES`).
    Unreadable(String),
}

/// `bytes` made fit to send: upright, at most `MAX_EDGE` on the long edge and `MAX_BYTES`
/// long. An upright image within both limits is returned unchanged. One that its EXIF
/// orientation turns is re-encoded upright, since agents do not apply it. A larger one is
/// scaled down, and a PNG still too long is re-encoded as JPEG. When no JPEG quality brings
/// it under `MAX_BYTES`, it is made smaller, a quarter off each edge at a time, until one
/// does.
pub fn prepare(bytes: Vec<u8>) -> Result<Image, PrepareError> {
    let media_type = match media_type(&bytes) {
        Some(kind @ ("image/png" | "image/jpeg")) => kind,
        _ => return Err(PrepareError::Unsupported),
    };
    let (decoded, turned) =
        decode_turned(&bytes).map_err(|e| PrepareError::Unreadable(e.to_string()))?;
    let scaled = decoded.width().max(decoded.height()) > MAX_EDGE;
    if !scaled && !turned && bytes.len() <= MAX_BYTES {
        return Ok(Image::from_bytes(bytes.into()));
    }
    let decoded = if scaled {
        resize_to(&decoded, MAX_EDGE)
    } else {
        decoded
    };
    if media_type == "image/png" {
        let png = encode_png(&decoded.to_rgba8());
        if png.len() <= MAX_BYTES {
            return Ok(Image::from_bytes(png.into()));
        }
    }
    let mut smaller = None;
    loop {
        let image = smaller.as_ref().unwrap_or(&decoded);
        for quality in JPEG_QUALITIES {
            let jpeg = encode_jpeg(image, quality).map_err(PrepareError::Unreadable)?;
            if jpeg.len() <= MAX_BYTES {
                return Ok(Image::from_bytes(jpeg.into()));
            }
        }
        let edge = image.width().max(image.height());
        if edge <= 1 {
            return Err(PrepareError::Unreadable("too large".into()));
        }
        // Each size from `decoded`, not from the last size tried: the steps do not blur
        // one another.
        smaller = Some(resize_to(&decoded, edge * 3 / 4));
    }
}

/// `pixels` encoded as PNG.
pub fn encode_png(pixels: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    pixels
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("PNG encoding to memory succeeds");
    out
}

/// The phone thumbnail of `data`, with the long edge `THUMBNAIL_EDGE`: a JPEG, or a PNG when
/// it has transparent areas (the shadow margins of a window screenshot), so that they show
/// what is behind as in the original rather than white. A PNG longer than
/// `THUMBNAIL_PNG_BYTES` is a JPEG laid on white instead. An image that is not longer than
/// `THUMBNAIL_EDGE` is returned as it is.
pub fn thumbnail(data: &ImageData) -> Result<ImageData, String> {
    if data.width.max(data.height) <= THUMBNAIL_EDGE {
        return Ok(data.clone());
    }
    let decoded = decode(&data.bytes).map_err(|e| e.to_string())?;
    let small = resize_to(&decoded, THUMBNAIL_EDGE);
    let (width, height) = (small.width(), small.height());
    let transparent = decoded
        .color()
        .has_alpha()
        .then(|| small.as_rgba8())
        .flatten()
        .filter(|pixels| pixels.pixels().any(|pixel| pixel.0[3] < 255));
    if let Some(pixels) = transparent {
        let png = encode_png(pixels);
        if png.len() <= THUMBNAIL_PNG_BYTES {
            return Ok(ImageData {
                media_type: "image/png",
                bytes: png.into(),
                width,
                height,
            });
        }
    }
    let jpeg = encode_jpeg(&small, THUMBNAIL_QUALITY)?;
    Ok(ImageData {
        media_type: "image/jpeg",
        bytes: jpeg.into(),
        width,
        height,
    })
}

/// `bytes` decoded and turned upright by their EXIF orientation, as viewers show them.
pub fn decode(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    decode_turned(bytes).map(|(image, _)| image)
}

/// `bytes` decoded upright, and whether their orientation turned or flipped them.
fn decode_turned(bytes: &[u8]) -> image::ImageResult<(DynamicImage, bool)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = orientation(&mut decoder);
    // As `ImageReader::decode` does (`from_decoder` does not): the pixels the header claims
    // must fit the default allocation limit, or a small file with a huge canvas is allocated.
    let mut limits = image::Limits::default();
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok((image, orientation != Orientation::NoTransforms))
}

/// The EXIF orientation `decoder` reads from the header; none when it cannot be read.
fn orientation(decoder: &mut impl ImageDecoder) -> Orientation {
    decoder.orientation().unwrap_or(Orientation::NoTransforms)
}

fn hash(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    URL_SAFE_NO_PAD.encode(&digest.as_ref()[..8])
}

fn media_type(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        _ => None,
    }
}

/// Width and height from the header, swapped when the EXIF orientation turns the image a
/// quarter: the size it is shown at. Nothing is decoded.
fn dimensions(bytes: &[u8]) -> image::ImageResult<(u32, u32)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let (width, height) = decoder.dimensions();
    Ok(match orientation(&mut decoder) {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    })
}

/// `image` scaled so its long edge is `edge`, keeping the aspect ratio.
fn resize_to(image: &DynamicImage, edge: u32) -> DynamicImage {
    let (w, h) = (image.width(), image.height());
    let long = w.max(h) as f64;
    let scale = |side: u32| ((side as f64 * edge as f64 / long).round() as u32).max(1);
    let (nw, nh) = if w >= h {
        (edge, scale(h))
    } else {
        (scale(w), edge)
    };
    DynamicImage::ImageRgba8(imageops::resize(
        &image.to_rgba8(),
        nw,
        nh,
        FilterType::Lanczos3,
    ))
}

fn encode_jpeg(image: &DynamicImage, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode_image(&DynamicImage::ImageRgb8(on_white(image)))
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// `image` without alpha, as JPEG takes it: laid on white, so that transparent areas (the
/// shadow margins of a window screenshot) do not turn black.
fn on_white(image: &DynamicImage) -> RgbImage {
    if !image.color().has_alpha() {
        return image.to_rgb8();
    }
    let rgba = image.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let a = u32::from(a);
        let blend = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
        Rgb([blend(r), blend(g), blend(b)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn gradient(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        })
    }

    /// Low-amplitude noise: too big as PNG, but JPEG can still bring it under the limit.
    fn noise(w: u32, h: u32) -> RgbaImage {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        RgbaImage::from_fn(w, h, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let b = state.to_le_bytes();
            Rgba([b[0] & 0x1f, b[1] & 0x1f, b[2] & 0x1f, 255])
        })
    }

    fn jpeg(pixels: &RgbaImage) -> Vec<u8> {
        encode_jpeg(&DynamicImage::ImageRgba8(pixels.clone()), 90).unwrap()
    }

    /// Truncated GIF header.
    const GIF: &[u8] = b"GIF89a\x01\x00";

    #[test]
    fn from_bytes_reads_png_and_jpeg_headers() {
        let pixels = gradient(3, 2);
        let png = Image::from_bytes(encode_png(&pixels).into());
        let data = png.data.as_ref().unwrap();
        assert_eq!(
            (data.media_type, data.width, data.height),
            ("image/png", 3, 2)
        );
        assert_eq!(png.id.len(), 11);
        let again = Image::from_bytes(encode_png(&pixels).into());
        assert_eq!(png.id, again.id);

        let jpg = Image::from_bytes(jpeg(&pixels).into());
        let data = jpg.data.as_ref().unwrap();
        assert_eq!(
            (data.media_type, data.width, data.height),
            ("image/jpeg", 3, 2)
        );
    }

    #[test]
    fn from_bytes_marks_truncated_gif_and_garbage_unavailable() {
        assert!(Image::from_bytes(GIF.into()).data.is_none());
        assert!(
            Image::from_bytes(b"not an image".as_slice().into())
                .data
                .is_none()
        );
    }

    #[test]
    fn unavailable_hashes_the_key() {
        let image = Image::unavailable(b"key");
        assert_eq!(image.id, hash(b"key"));
        assert!(image.data.is_none());
    }

    #[test]
    fn prepare_keeps_small_png_as_is() {
        let png = encode_png(&gradient(800, 600));
        let image = prepare(png.clone()).unwrap();
        let data = image.data.unwrap();
        assert_eq!(data.media_type, "image/png");
        assert_eq!(&*data.bytes, png.as_slice());
    }

    #[test]
    fn prepare_downscales_long_edge_to_max_edge() {
        let image = prepare(encode_png(&gradient(3000, 1000))).unwrap();
        let data = image.data.unwrap();
        assert_eq!(data.width, MAX_EDGE);
        let expected = (1000.0 * MAX_EDGE as f64 / 3000.0).round() as i64;
        assert!(
            (data.height as i64 - expected).abs() <= 1,
            "height {}",
            data.height
        );
    }

    #[test]
    fn prepare_reencodes_oversized_png_as_jpeg_under_limit() {
        let png = encode_png(&noise(2000, 2000));
        assert!(png.len() > MAX_BYTES);
        let data = prepare(png).unwrap().data.unwrap();
        assert_eq!(data.media_type, "image/jpeg");
        assert!(data.bytes.len() <= MAX_BYTES);
    }

    #[test]
    fn prepare_shrinks_what_no_jpeg_quality_fits() {
        // Full-amplitude noise: too long as JPEG at every quality at 2000×2000.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let pixels = RgbaImage::from_fn(2000, 2000, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let b = state.to_le_bytes();
            Rgba([b[0], b[1], b[2], 255])
        });
        let data = prepare(encode_png(&pixels)).unwrap().data.unwrap();
        assert_eq!(data.media_type, "image/jpeg");
        assert!(data.bytes.len() <= MAX_BYTES, "{} bytes", data.bytes.len());
        let (width, height) = (data.width, data.height);
        assert!(width < 2000 && width == height, "{width}x{height}");
    }

    #[test]
    fn prepare_rejects_unsupported_format() {
        assert_eq!(prepare(GIF.to_vec()), Err(PrepareError::Unsupported));
        let png = encode_png(&gradient(64, 64));
        let truncated = png[..png.len() / 2].to_vec();
        assert!(matches!(
            prepare(truncated),
            Err(PrepareError::Unreadable(_))
        ));
    }

    #[test]
    fn thumbnail_is_jpeg_with_long_edge_1024() {
        let image = Image::from_bytes(encode_png(&gradient(3000, 1500)).into());
        let thumb = thumbnail(image.data.as_ref().unwrap()).unwrap();
        assert_eq!(thumb.media_type, "image/jpeg");
        assert_eq!((thumb.width, thumb.height), (THUMBNAIL_EDGE, 512));
        assert_eq!(dimensions(&thumb.bytes).unwrap(), (1024, 512));
    }

    /// A window screenshot: a transparent shadow margin (the left half) beside the opaque
    /// window.
    fn window_screenshot(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                Rgba([0, 0, 0, 0])
            } else {
                Rgba([200, 30, 30, 255])
            }
        })
    }

    #[test]
    fn jpeg_turns_transparent_areas_white() {
        let bytes = jpeg(&window_screenshot(1200, 600));
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgb8();
        let margin = decoded.get_pixel(100, 300).0;
        assert!(margin.iter().all(|&c| c >= 245), "{margin:?}");
        let window = decoded.get_pixel(900, 300).0;
        assert!(window[0] > 150 && window[1] < 80, "{window:?}");
    }

    #[test]
    fn thumbnail_keeps_transparent_areas_transparent() {
        let image = Image::from_bytes(encode_png(&window_screenshot(2048, 1024)).into());
        let thumb = thumbnail(image.data.as_ref().unwrap()).unwrap();
        assert_eq!(thumb.media_type, "image/png");
        assert_eq!((thumb.width, thumb.height), (THUMBNAIL_EDGE, 512));
        let decoded = image::load_from_memory(&thumb.bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(100, 256).0[3], 0);
        let window = decoded.get_pixel(900, 256).0;
        assert!(
            window[0] > 150 && window[1] < 80 && window[3] == 255,
            "{window:?}"
        );
    }

    #[test]
    fn thumbnail_of_an_opaque_png_is_jpeg() {
        let pixels = RgbaImage::from_fn(2048, 1024, |x, y| {
            Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        });
        let image = Image::from_bytes(encode_png(&pixels).into());
        assert_eq!(
            thumbnail(image.data.as_ref().unwrap()).unwrap().media_type,
            "image/jpeg"
        );
    }

    #[test]
    fn thumbnail_too_long_as_png_is_jpeg_on_white() {
        // A transparent margin beside full-range noise: as PNG it would not fit the
        // thumbnail's budget.
        let mut pixels = window_screenshot(2048, 2048);
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        for (x, _, pixel) in pixels.enumerate_pixels_mut() {
            if x >= 1024 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let b = state.to_le_bytes();
                *pixel = Rgba([b[0], b[1], b[2], 255]);
            }
        }
        let image = Image::from_bytes(encode_png(&pixels).into());
        let thumb = thumbnail(image.data.as_ref().unwrap()).unwrap();
        assert_eq!(thumb.media_type, "image/jpeg");
        assert!(thumb.bytes.len() <= THUMBNAIL_PNG_BYTES);
        let decoded = image::load_from_memory(&thumb.bytes).unwrap().to_rgb8();
        let margin = decoded.get_pixel(100, 512).0;
        assert!(margin.iter().all(|&c| c >= 245), "{margin:?}");
    }

    /// Left half red, right half blue: shown turned a quarter clockwise (EXIF orientation
    /// 6), the red half is on top.
    fn halves(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, _| {
            if x < w / 2 {
                Rgba([220, 20, 20, 255])
            } else {
                Rgba([20, 20, 220, 255])
            }
        })
    }

    /// `pixels` as a JPEG whose EXIF orientation is `orientation`, the way a phone camera
    /// saves a portrait photo (6: turn a quarter clockwise to show it).
    fn turned_jpeg(pixels: &RgbaImage, orientation: u8) -> Vec<u8> {
        use image::ImageEncoder as _;
        // Big-endian TIFF header, then one IFD entry: Orientation (0x0112), SHORT, 1.
        let mut exif = b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        exif.extend([0, orientation, 0, 0, 0, 0, 0, 0]);
        let mut out = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut out, 90);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .encode_image(&DynamicImage::ImageRgba8(pixels.clone()).to_rgb8())
            .unwrap();
        out
    }

    /// Whether the top of `bytes`, decoded without regard to EXIF, is red and the bottom blue.
    fn red_on_top(bytes: &[u8]) -> bool {
        let pixels = image::load_from_memory(bytes).unwrap().to_rgb8();
        let (w, h) = pixels.dimensions();
        let top = pixels.get_pixel(w / 2, h / 8).0;
        let bottom = pixels.get_pixel(w / 2, h * 7 / 8).0;
        top[0] > 150 && top[2] < 100 && bottom[2] > 150 && bottom[0] < 100
    }

    #[test]
    fn from_bytes_reports_the_upright_size_of_a_turned_jpeg() {
        let image = Image::from_bytes(turned_jpeg(&halves(40, 20), 6).into());
        let data = image.data.unwrap();
        assert_eq!((data.width, data.height), (20, 40));
    }

    #[test]
    fn decode_turns_the_image_upright() {
        let upright = decode(&turned_jpeg(&halves(40, 20), 6)).unwrap();
        assert_eq!((upright.width(), upright.height()), (20, 40));
        assert!(red_on_top(&encode_png(&upright.to_rgba8())));
    }

    #[test]
    fn prepare_turns_an_in_limit_jpeg_upright() {
        let jpeg = turned_jpeg(&halves(64, 32), 6);
        assert!(jpeg.len() <= MAX_BYTES);
        let data = prepare(jpeg.clone()).unwrap().data.unwrap();
        assert!(*data.bytes != *jpeg, "re-encoded");
        assert_eq!(data.media_type, "image/jpeg");
        assert_eq!((data.width, data.height), (32, 64));
        // Upright pixels, with no orientation left for a viewer to apply again.
        assert_eq!(dimensions(&data.bytes).unwrap(), (32, 64));
        assert!(red_on_top(&data.bytes));
    }

    #[test]
    fn prepare_keeps_an_in_limit_jpeg_without_orientation_as_is() {
        let jpeg = turned_jpeg(&halves(64, 32), 1);
        let data = prepare(jpeg.clone()).unwrap().data.unwrap();
        assert!(*data.bytes == *jpeg, "kept as is");
    }

    #[test]
    fn thumbnail_of_a_turned_jpeg_is_upright() {
        let image = Image::from_bytes(turned_jpeg(&halves(2048, 1024), 6).into());
        let data = image.data.as_ref().unwrap();
        assert_eq!((data.width, data.height), (1024, 2048));
        let thumb = thumbnail(data).unwrap();
        assert_eq!((thumb.width, thumb.height), (512, THUMBNAIL_EDGE));
        assert_eq!(dimensions(&thumb.bytes).unwrap(), (512, 1024));
        assert!(red_on_top(&thumb.bytes));
    }

    /// A PNG whose header claims a 12000×12000 RGBA canvas (576 MB decoded), followed by
    /// the start of its data: a decompression bomb's shape.
    fn oversized_png() -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &byte in bytes {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    crc = if crc & 1 == 1 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let body = [kind.as_slice(), data].concat();
            let length = u32::try_from(data.len()).unwrap().to_be_bytes();
            [&length[..], &body, &crc32(&body).to_be_bytes()].concat()
        }
        let edge = 12_000u32.to_be_bytes();
        let header = [&edge[..], &edge, &[8, 6, 0, 0, 0]].concat();
        [
            b"\x89PNG\r\n\x1a\n".as_slice(),
            &chunk(b"IHDR", &header),
            &chunk(b"IDAT", &[0x78, 0x9c, 0x63, 0x00, 0x00]),
        ]
        .concat()
    }

    #[test]
    fn an_oversized_canvas_is_refused_before_it_is_allocated() {
        let bomb = oversized_png();
        let image = Image::from_bytes(bomb.clone().into());
        let data = image.data.as_ref().expect("the header alone is read");
        assert_eq!((data.width, data.height), (12_000, 12_000));
        let refused = decode(&bomb).unwrap_err();
        assert!(
            matches!(refused, image::ImageError::Limits(_)),
            "{refused:?}"
        );
        let refused = refused.to_string();
        assert_eq!(
            prepare(bomb),
            Err(PrepareError::Unreadable(refused.clone()))
        );
        assert_eq!(thumbnail(data).unwrap_err(), refused);
    }

    #[test]
    fn thumbnail_of_small_image_is_the_original() {
        let image = Image::from_bytes(encode_png(&gradient(900, 600)).into());
        let data = image.data.unwrap();
        let thumb = thumbnail(&data).unwrap();
        assert!(Arc::ptr_eq(&thumb.bytes, &data.bytes));
    }
}
