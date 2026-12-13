use image::{ImageFormat, ImageReader, Limits};
use meerkat_release::http::{FetchLimits, get};
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
    time::Duration,
};
use tokio::runtime::Runtime;

const MAX_FILE: usize = 1024 * 1024;

fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(64, 64).to_rgba8();
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

// Walk fixed relative names using directory handles so replacing a component with
// a symlink during a remote read cannot redirect the opened file.
#[cfg(unix)]
fn open_local(root: &Path, relative: &str) -> Option<fs::File> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::fs::OpenOptionsExt,
        },
    };
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .ok()?;
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part).ok()?;
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: file owns the live directory fd; name is NUL-terminated. openat
        // returns a newly owned fd or -1. None of these flags needs a mode argument.
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return None;
        }
        // SAFETY: openat returned a valid fd, which is transferred exactly once.
        file = unsafe { fs::File::from_raw_fd(fd) };
    }
    Some(file)
}

#[cfg(windows)]
fn open_local(root: &Path, relative: &str) -> Option<fs::File> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
        path::PathBuf,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_OPEN_REPARSE_POINT, GetFinalPathNameByHandleW,
    };
    let mut path = root.to_owned();
    for part in relative.split('/') {
        path.push(part);
        if fs::symlink_metadata(&path).ok()?.file_type().is_symlink() {
            return None;
        }
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    // Check the resolved file handle so a concurrently replaced parent junction
    // cannot redirect this read outside the registered checkout.
    let mut buf = vec![0u16; 32768];
    // SAFETY: file owns the live handle; buf is writable for the passed length.
    let len = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0)
    } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    PathBuf::from(OsString::from_wide(&buf[..len]))
        .starts_with(root)
        .then_some(file)
}

fn local(root: &Path, relative: &str) -> Option<Vec<u8>> {
    let file = open_local(root, relative)?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE as u64 {
        return None;
    }
    let mut data = Vec::new();
    file.take(MAX_FILE as u64 + 1).read_to_end(&mut data).ok()?;
    if data.len() > MAX_FILE {
        return None;
    }
    png(&data)
}

pub(super) fn load(
    root: &Path,
    owner: Option<&str>,
    owner_id: Option<u64>,
    runtime: &Runtime,
) -> Vec<u8> {
    for name in [
        "logo.png",
        "favicon.png",
        "favicon.ico",
        "public/logo.png",
        "public/favicon.png",
        "public/favicon.ico",
        "assets/logo.png",
        ".github/logo.png",
        "docs/logo.png",
    ] {
        if let Some(icon) = local(root, name) {
            return icon;
        }
    }
    let url = match (owner_id, owner) {
        (Some(id), _) => format!("https://avatars.githubusercontent.com/u/{id}?s=64"),
        (_, Some(owner)) => format!("https://avatars.githubusercontent.com/{owner}?s=64"),
        _ => return vec![],
    };
    let limits = FetchLimits {
        max_body: MAX_FILE as u64,
        timeout: Duration::from_secs(4),
        max_redirects: 0,
    };
    runtime
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(5), get(&url, &limits))
                .await
                .ok()?
                .ok()
        })
        .and_then(|b| png(&b))
        .unwrap_or_default()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn local_icon_read_rejects_symlinked_files_and_parent_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        let logo = temp.path().join("logo.png");
        image::RgbaImage::new(2, 2).save(&logo).unwrap();
        std::os::unix::fs::symlink(&logo, root.join("logo.png")).unwrap();
        std::os::unix::fs::symlink(temp.path(), root.join("public")).unwrap();
        assert!(local(&root, "logo.png").is_none());
        assert!(local(&root, "public/logo.png").is_none());
    }
}
