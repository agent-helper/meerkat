//! Bounded, epoch-scoped photo staging. No client paths are accepted.
use meerkat_protocol::v1 as pb;
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

/// Largest photo, and all of one message's photos together: Claude Code's byte budget for an
/// image, as for the desktop's ([`meerkat_presentation::images::MAX_BYTES`]). Claude Code re-encodes a
/// larger image before sending it and saves that copy, whose id then differs from the
/// photo's: the phone would read it again and briefly find it missing.
pub const MAX_IMAGE: usize = meerkat_presentation::images::MAX_BYTES;
pub const MAX_TOTAL: usize = meerkat_presentation::images::MAX_BYTES;
pub const MAX_COUNT: usize = 4;
/// Bytes per uploaded or read chunk. Each chunk is a request answered before the
/// connection reads the next, so a photo takes two round trips; a whole photo in one
/// would hold up the requests behind it for longer on a slow link.
pub const CHUNK: usize = 256 * 1024;
const TTL: Duration = Duration::from_secs(24 * 60 * 60);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photo {
    pub id: String,
    pub media_type: String,
    pub bytes: usize,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    /// The image's bytes, as uploaded.
    pub content: Arc<[u8]>,
}
impl From<&Photo> for pb::Photo {
    fn from(photo: &Photo) -> Self {
        Self {
            id: photo.id.clone(),
            media_type: photo.media_type.clone(),
            bytes: photo.bytes as u64,
            sha256: photo.sha256.clone(),
            width: photo.width,
            height: photo.height,
        }
    }
}
/// A phone's staging request, read from `AttachmentRequest.kind`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Put {
        upload_id: String,
        media_type: String,
        bytes: usize,
        sha256: String,
        offset: usize,
        /// This chunk's bytes, raw.
        chunk: Vec<u8>,
    },
    Delete {
        attachment_id: String,
    },
}
impl Request {
    /// `kind`, or `None` when it is unset: a newer kind this Host doesn't know. Sizes past
    /// `usize` read as `usize::MAX`, which validation refuses.
    pub fn from_pb(kind: Option<pb::attachment_request::Kind>) -> Option<Self> {
        use pb::attachment_request::Kind;
        let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        Some(match kind? {
            Kind::Put(put) => Self::Put {
                upload_id: put.upload_id,
                media_type: put.media_type,
                bytes: size(put.bytes),
                sha256: put.sha256,
                offset: size(put.offset),
                chunk: put.chunk,
            },
            Kind::Delete(delete) => Self::Delete {
                attachment_id: delete.attachment_id,
            },
        })
    }
}
struct Entry {
    owner: String,
    upload_id: String,
    media_type: String,
    bytes: usize,
    sha256: String,
    data: Vec<u8>,
    photo: Option<Photo>,
    created: Instant,
}
#[derive(Default)]
pub struct Store {
    entries: BTreeMap<String, Entry>,
}
pub fn capabilities() -> pb::AttachmentCapabilities {
    pb::AttachmentCapabilities {
        version: 1,
        media_types: vec!["image/jpeg".into(), "image/png".into()],
        max_image_bytes: MAX_IMAGE as u64,
        max_message_bytes: MAX_TOTAL as u64,
        max_count: MAX_COUNT as u32,
        chunk_bytes: CHUNK as u64,
        expires_after_seconds: TTL.as_secs(),
        max_dimension: 8192,
        max_pixels: 16_000_000,
    }
}
fn digest(data: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
impl Store {
    fn cleanup(&mut self) {
        self.entries.retain(|_, e| e.created.elapsed() < TTL);
    }
    pub fn request(
        &mut self,
        owner: &str,
        request: &Request,
    ) -> Result<pb::AttachmentResult, &'static str> {
        use pb::attachment_result::{Delete, Kind, Put};
        self.cleanup();
        match request {
            Request::Delete { attachment_id } => {
                if self
                    .entries
                    .get(attachment_id)
                    .is_none_or(|e| e.owner != owner)
                {
                    return Err("attachment_not_found");
                }
                self.entries.remove(attachment_id);
                Ok(pb::AttachmentResult {
                    kind: Some(Kind::Delete(Delete {})),
                })
            }
            Request::Put {
                upload_id,
                media_type,
                bytes,
                sha256,
                offset,
                chunk,
            } => {
                if upload_id.is_empty()
                    || upload_id.len() > 128
                    || !matches!(media_type.as_str(), "image/jpeg" | "image/png")
                    || *bytes == 0
                    || *bytes > MAX_IMAGE
                    || sha256.len() != 64
                    || !sha256
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    || chunk.is_empty()
                    || chunk.len() > CHUNK
                {
                    return Err("invalid_attachment");
                }
                // A nonzero first chunk is still invalid; Begin is explicit.
                if *offset != 0
                    && !self
                        .entries
                        .values()
                        .any(|e| e.owner == owner && e.upload_id == *upload_id)
                {
                    return Err("invalid_offset");
                }
                let begun = self.begin(owner, upload_id, media_type, *bytes, sha256)?;
                let id = begun.attachment_id;
                let e = self.entries.get_mut(&id).unwrap();
                let end = offset.checked_add(chunk.len()).ok_or("invalid_offset")?;
                if *offset > e.data.len() || end > e.bytes {
                    return Err("invalid_offset");
                }
                if *offset < e.data.len() {
                    if end > e.data.len() || e.data[*offset..end] != chunk[..] {
                        return Err("id_conflict");
                    }
                } else {
                    e.data.extend_from_slice(chunk);
                }
                if e.data.len() == e.bytes && e.photo.is_none() {
                    let result = (|| {
                        if digest(&e.data) != e.sha256 {
                            return Err("attachment_checksum");
                        }
                        let format = image::guess_format(&e.data).map_err(|_| "invalid_image")?;
                        if !matches!(
                            (e.media_type.as_str(), format),
                            ("image/png", image::ImageFormat::Png)
                                | ("image/jpeg", image::ImageFormat::Jpeg)
                        ) {
                            return Err("invalid_image");
                        }
                        let mut reader =
                            image::ImageReader::with_format(std::io::Cursor::new(&e.data), format);
                        let mut limits = image::Limits::default();
                        limits.max_image_width = Some(8192);
                        limits.max_image_height = Some(8192);
                        limits.max_alloc = Some(64 * 1024 * 1024);
                        reader.limits(limits);
                        let image = reader.decode().map_err(|_| "invalid_image")?;
                        if u64::from(image.width()) * u64::from(image.height()) > 16000000 {
                            return Err("invalid_image");
                        }
                        Ok(Photo {
                            id: id.clone(),
                            media_type: e.media_type.clone(),
                            bytes: e.bytes,
                            sha256: e.sha256.clone(),
                            width: image.width(),
                            height: image.height(),
                            content: e.data.as_slice().into(),
                        })
                    })();
                    match result {
                        Ok(p) => e.photo = Some(p),
                        Err(error) => {
                            self.entries.remove(&id);
                            return Err(error);
                        }
                    }
                }
                let e = &self.entries[&id];
                Ok(pb::AttachmentResult {
                    kind: Some(Kind::Put(Put {
                        next_offset: e.data.len() as u64,
                        complete: e.photo.is_some(),
                        attachment: e.photo.as_ref().map(pb::Photo::from),
                        attachment_id: id,
                    })),
                })
            }
        }
    }
    /// Initializes staging without accepting an empty Put. Exact metadata retries resume.
    pub fn begin(
        &mut self,
        owner: &str,
        upload_id: &str,
        media_type: &str,
        bytes: usize,
        sha256: &str,
    ) -> Result<pb::attachment_result::Put, &'static str> {
        self.cleanup();
        if upload_id.is_empty()
            || upload_id.len() > 128
            || !matches!(media_type, "image/jpeg" | "image/png")
            || bytes == 0
            || bytes > MAX_IMAGE
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("invalid_attachment");
        }
        let existing = self
            .entries
            .iter()
            .find(|(_, e)| e.owner == owner && e.upload_id == upload_id)
            .map(|(id, _)| id.clone());
        let id = if let Some(id) = existing {
            id
        } else {
            if self.entries.len() >= 64
                || self.entries.values().map(|e| e.bytes).sum::<usize>() + bytes > 16 * 1024 * 1024
            {
                return Err("attachment_capacity");
            }
            let id = super::protocol::random_token(24);
            self.entries.insert(
                id.clone(),
                Entry {
                    owner: owner.into(),
                    upload_id: upload_id.into(),
                    media_type: media_type.into(),
                    bytes,
                    sha256: sha256.into(),
                    data: Vec::new(),
                    photo: None,
                    created: Instant::now(),
                },
            );
            id
        };
        let e = &self.entries[&id];
        if e.media_type != media_type || e.bytes != bytes || e.sha256 != sha256 {
            return Err("id_conflict");
        }
        Ok(pb::attachment_result::Put {
            next_offset: e.data.len() as u64,
            complete: e.photo.is_some(),
            attachment: e.photo.as_ref().map(pb::Photo::from),
            attachment_id: id,
        })
    }
    pub fn resolve(&mut self, owner: &str, ids: &[String]) -> Result<Vec<Photo>, &'static str> {
        self.cleanup();
        if ids.len() > MAX_COUNT {
            return Err("too_many_attachments");
        }
        let mut result = Vec::new();
        for id in ids {
            if result.iter().any(|p: &Photo| &p.id == id) {
                return Err("duplicate_attachment");
            }
            result.push(
                self.entries
                    .get(id)
                    .filter(|e| e.owner == owner)
                    .and_then(|e| e.photo.clone())
                    .ok_or("attachment_not_found")?,
            );
        }
        if result.iter().map(|p| p.bytes).sum::<usize>() > MAX_TOTAL {
            return Err("attachments_too_large");
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 3)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }
    fn put(data: &[u8], offset: usize, chunk: &[u8]) -> Request {
        Request::Put {
            upload_id: "upload".into(),
            media_type: "image/png".into(),
            bytes: data.len(),
            sha256: digest(data),
            offset,
            chunk: chunk.to_vec(),
        }
    }
    /// The put result `result` is.
    fn put_result(result: pb::AttachmentResult) -> pb::attachment_result::Put {
        match result.kind {
            Some(pb::attachment_result::Kind::Put(put)) => put,
            other => panic!("not a put: {other:?}"),
        }
    }
    #[test]
    fn chunks_retries_ownership_and_delete() {
        let data = png();
        let mut s = Store::default();
        let a = s.request("a", &put(&data, 0, &data[..8])).unwrap();
        assert_eq!(a, s.request("a", &put(&data, 0, &data[..8])).unwrap());
        let id = put_result(a).attachment_id;
        assert!(s.resolve("a", std::slice::from_ref(&id)).is_err());
        assert_eq!(
            s.request("a", &put(&data, 9, &data[9..])).unwrap_err(),
            "invalid_offset"
        );
        let complete = s.request("a", &put(&data, 8, &data[8..])).unwrap();
        assert!(put_result(complete.clone()).complete);
        assert_eq!(
            complete,
            s.request("a", &put(&data, 8, &data[8..])).unwrap()
        );
        let p = s.resolve("a", std::slice::from_ref(&id)).unwrap();
        assert_eq!((p[0].width, p[0].height), (2, 3));
        assert!(s.resolve("b", std::slice::from_ref(&id)).is_err());
        assert_eq!(
            s.resolve("a", &[id.clone(), id.clone()]).unwrap_err(),
            "duplicate_attachment"
        );
        s.request(
            "a",
            &Request::Delete {
                attachment_id: id.clone(),
            },
        )
        .unwrap();
        assert!(s.resolve("a", &[id]).is_err());
        assert_eq!(*p[0].content, *data);
    }
    /// A PNG of noise, which does not compress: about `w`×`h`×3 bytes.
    fn noise_png(w: u32, h: u32, seed: u64) -> Vec<u8> {
        let mut state = seed;
        let pixels = image::RgbImage::from_fn(w, h, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            image::Rgb([state as u8, (state >> 8) as u8, (state >> 16) as u8])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        pixels.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }
    /// Uploads `data` whole, in chunks, and returns its attachment id.
    fn upload(s: &mut Store, upload_id: &str, data: &[u8]) -> String {
        let mut reply = None;
        for (n, chunk) in data.chunks(CHUNK).enumerate() {
            let mut request = put(data, n * CHUNK, chunk);
            if let Request::Put { upload_id: id, .. } = &mut request {
                *id = upload_id.into();
            }
            reply = Some(put_result(s.request("a", &request).unwrap()));
        }
        let reply = reply.unwrap();
        assert!(reply.complete);
        reply.attachment_id
    }
    #[test]
    fn put_accepts_raw_chunk_bytes() {
        let caps = capabilities();
        assert_eq!(caps.chunk_bytes, CHUNK as u64);
        let data = noise_png(300, 300, 3);
        assert!(data.len() > CHUNK);
        let mut s = Store::default();
        let request = Request::from_pb(Some(pb::attachment_request::Kind::Put(
            pb::attachment_request::Put {
                upload_id: "raw".into(),
                media_type: "image/png".into(),
                bytes: data.len() as u64,
                sha256: digest(&data),
                offset: 0,
                chunk: data[..caps.chunk_bytes as usize].to_vec(),
            },
        )))
        .unwrap();
        let first = put_result(s.request("a", &request).unwrap());
        assert_eq!(first.next_offset, CHUNK as u64);
        assert!(!first.complete && first.attachment.is_none());
        // More than a chunk at once is refused.
        let mut over = put(&data, 0, &data[..CHUNK + 1]);
        if let Request::Put { upload_id, .. } = &mut over {
            *upload_id = "over".into();
        }
        assert_eq!(s.request("a", &over).unwrap_err(), "invalid_attachment");
    }
    #[test]
    fn a_photo_goes_up_in_256_kib_chunks() {
        assert_eq!(capabilities().chunk_bytes, 262_144);
        // Bigger than a chunk, so it goes up as a full chunk and a partial one.
        let data = noise_png(300, 300, 7);
        assert!(data.len() > CHUNK && data.len() <= MAX_IMAGE);
        let mut s = Store::default();
        let id = upload(&mut s, "big", &data);
        assert_eq!(s.resolve("a", &[id]).unwrap()[0].bytes, data.len());
    }
    #[test]
    fn photos_fit_claude_codes_image_budget() {
        // Claude Code re-encodes a larger image before sending it: the history copy would not
        // keep the photo's id.
        let caps = capabilities();
        assert_eq!(caps.max_image_bytes, 512_000);
        assert_eq!(caps.max_message_bytes, 512_000);
        let data = png();
        let mut s = Store::default();
        let mut over = put(&data, 0, &data[..8]);
        if let Request::Put { bytes, .. } = &mut over {
            *bytes = 512_001;
        }
        assert_eq!(s.request("a", &over).unwrap_err(), "invalid_attachment");
        let (a, b) = (noise_png(300, 290, 1), noise_png(300, 290, 2));
        let total = a.len() + b.len();
        assert!(total > 512_000 && total <= 512 * 1024, "{total}");
        let ids = [upload(&mut s, "a", &a), upload(&mut s, "b", &b)];
        assert_eq!(s.resolve("a", &ids).unwrap_err(), "attachments_too_large");
        assert_eq!(s.resolve("a", &ids[..1]).unwrap().len(), 1);
    }
    #[test]
    fn validation_expiry_and_capacity() {
        let data = png();
        let mut s = Store::default();
        let mut bad = put(&data, 0, &data);
        if let Request::Put { sha256, .. } = &mut bad {
            *sha256 = "0".repeat(64);
        }
        assert_eq!(s.request("a", &bad).unwrap_err(), "attachment_checksum");
        assert!(s.entries.is_empty());
        let bad = b"not a png";
        assert_eq!(
            s.request("a", &put(bad, 0, bad)).unwrap_err(),
            "invalid_image"
        );
        let id = put_result(s.request("a", &put(&data, 0, &data)).unwrap()).attachment_id;
        s.entries.get_mut(&id).unwrap().created = Instant::now() - TTL;
        assert!(s.resolve("a", &[id]).is_err());
        assert!(s.entries.is_empty());
        for n in 0..64 {
            let mut req = put(&data, 0, &data[..8]);
            if let Request::Put { upload_id, .. } = &mut req {
                *upload_id = n.to_string();
            }
            s.request("a", &req).unwrap();
        }
        assert_eq!(
            s.request("a", &put(&data, 0, &data)).unwrap_err(),
            "attachment_capacity"
        );
    }
}
