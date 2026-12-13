//! Persistent copies of the bounded PNG thumbnails returned by a Host.
use super::ProjectKey;
use image::{ImageFormat, ImageReader, Limits};
use meerkat_release::manifest::sha256_hex;
use std::{
    fs,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

// Match the GithubRepo wire limits. Cache files can also have been modified locally.
const MAX_BYTES: usize = 24 * 1024;
const MAX_DIMENSION: u32 = 64;

fn path(config_path: &Path, key: &ProjectKey) -> PathBuf {
    config_path
        .with_file_name("project-icons")
        .join(sha256_hex(key.0.as_str().as_bytes()))
        .join(format!("{}.png", sha256_hex(key.1.as_bytes())))
}

fn validate(bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Oversized project icon",
        ));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(())
}

pub(super) fn read(config_path: &Path, key: &ProjectKey) -> Option<Arc<[u8]>> {
    let file = fs::File::open(path(config_path, key)).ok()?;
    let mut bytes = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    validate(&bytes).ok()?;
    Some(bytes.into())
}

pub(super) fn write(config_path: &Path, key: &ProjectKey, bytes: &[u8]) -> io::Result<()> {
    validate(bytes)?;
    let target = path(config_path, key);
    let directory = target.parent().expect("icon has a host directory");
    fs::create_dir_all(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(bytes)?;
    staged.persist(target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::DynamicImage;
    use meerkat_protocol::view::HostId;

    fn key(host: &str) -> ProjectKey {
        (HostId::new(host).unwrap(), "../../same-project".into())
    }

    fn png(width: u32) -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(width, 1)
            .write_to(&mut output, ImageFormat::Png)
            .unwrap();
        output.into_inner()
    }

    #[test]
    fn same_project_on_two_hosts_and_two_instances_has_independent_files() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("first/config.json");
        let other_config = dir.path().join("second/config.json");
        let first = key("host-a");
        let second = key("host-b");
        let icon = png(64);
        write(&config, &first, &icon).unwrap();
        assert!(path(&config, &first).starts_with(dir.path().join("first/project-icons")));
        assert_eq!(read(&config, &first).as_deref(), Some(icon.as_slice()));
        assert!(read(&config, &second).is_none());
        assert!(read(&other_config, &first).is_none());
        let replacement = png(32);
        write(&config, &first, &replacement).unwrap();
        assert_eq!(
            read(&config, &first).as_deref(),
            Some(replacement.as_slice())
        );
    }

    #[test]
    fn invalid_refresh_preserves_existing_icon_and_corrupt_disk_entries_miss() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let project = key("host");
        let icon = png(1);
        write(&config, &project, &icon).unwrap();
        for invalid in [icon[..24].to_vec(), png(65), vec![0; MAX_BYTES + 1]] {
            assert_eq!(
                write(&config, &project, &invalid).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(read(&config, &project).as_deref(), Some(icon.as_slice()));
        }
        fs::write(path(&config, &project), &icon[..24]).unwrap();
        assert!(read(&config, &project).is_none());
    }
}
