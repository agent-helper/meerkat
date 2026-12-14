//! Finds the newest Host release for this protocol revision and target on GitHub Releases.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use serde::Deserialize;

use crate::http::{self, FetchLimits};
use crate::manifest::{HostManifest, ManifestAsset, validate};
use crate::{HostVersion, MANIFEST_NAME, SIGNATURE_NAME, assets_for, verify_manifest};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FetchError {
    #[error("GitHub rate limit reached")]
    RateLimited,
    #[error("unexpected HTTP status {0}")]
    Status(u16),
    #[error("response is too large")]
    TooLarge,
    #[error("request timed out")]
    Timeout,
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("{0}")]
    Io(String),
    #[error("malformed response: {0}")]
    Malformed(String),
    /// No release key is configured: no release could ever verify, so none is fetched.
    #[error("no release key is configured to verify Host releases")]
    NoTrustedKeys,
    /// Host releases were listed, but none had a manifest signed by a trusted key.
    #[error("no Host release could be verified")]
    Unverifiable,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GithubAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait ReleaseSource: Send + Sync {
    fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>>;
    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>>;
    fn download<'a>(
        &'a self,
        url: &'a str,
        dest: &'a Path,
        expected_size: u64,
    ) -> BoxFuture<'a, Result<String, FetchError>>;
}

/// The real source: anonymous GitHub REST plus release asset downloads.
pub struct GithubSource;

impl ReleaseSource for GithubSource {
    fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>> {
        Box::pin(async {
            let url = format!(
                "https://api.github.com/repos/{}/releases?per_page=30",
                crate::RELEASE_REPO
            );
            let body = http::get_with(
                &url,
                Some("application/vnd.github+json"),
                &FetchLimits::default(),
            )
            .await?;
            serde_json::from_slice(&body).map_err(|e| FetchError::Malformed(e.to_string()))
        })
    }

    fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
        Box::pin(async move { http::get(url, &FetchLimits::default()).await })
    }

    fn download<'a>(
        &'a self,
        url: &'a str,
        dest: &'a Path,
        expected_size: u64,
    ) -> BoxFuture<'a, Result<String, FetchError>> {
        Box::pin(async move {
            let limits = FetchLimits {
                max_body: expected_size,
                ..FetchLimits::default()
            };
            http::download(url, dest, expected_size, &limits).await
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableHost {
    /// Informational; every decision uses the signed `manifest.version`.
    pub tag: String,
    pub manifest: HostManifest,
    /// Manifest asset and its download URL from the same release.
    pub assets: Vec<(ManifestAsset, String)>,
}

const TAG_PREFIX: &str = "host-v";

/// A release's manifest after the signature and consistency checks, with the release it came from.
struct Verified<'a> {
    release: &'a GithubRelease,
    manifest: HostManifest,
}

fn eligible(release: &GithubRelease) -> bool {
    !release.draft && !release.prerelease && release.tag_name.starts_with(TAG_PREFIX)
}

fn asset_url<'a>(release: &'a GithubRelease, name: &str) -> Option<&'a str> {
    release
        .assets
        .iter()
        .find(|a| a.name == name)
        .map(|a| a.browser_download_url.as_str())
}

/// Fetches and verifies the release's own manifest and signature. `Ok(None)` means this release
/// is unusable (files missing, bad signature, inconsistent manifest); network failures are errors.
async fn load<'a>(
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    release: &'a GithubRelease,
) -> Result<Option<Verified<'a>>, FetchError> {
    let (Some(manifest_url), Some(signature_url)) = (
        asset_url(release, MANIFEST_NAME),
        asset_url(release, SIGNATURE_NAME),
    ) else {
        return Ok(None);
    };
    let manifest_bytes = source.get(manifest_url).await?;
    let signature = source.get(signature_url).await?;
    let Ok(manifest) = verify_manifest(&manifest_bytes, &signature, keys) else {
        return Ok(None);
    };
    if validate(&manifest).is_err() {
        return Ok(None);
    }
    Ok(Some(Verified { release, manifest }))
}

/// The eligible release whose signed manifest matches `revision`, carries every file `target`
/// needs (each present in that same release), and has the highest signed version (semver; the
/// tag and GitHub's list order do not count, and of equal versions the first listed wins).
///
/// Errors rather than "nothing found" when nothing could be verified: no trusted key at all
/// ([`FetchError::NoTrustedKeys`], before any request), or Host releases exist but none has a
/// manifest signed by a trusted key ([`FetchError::Unverifiable`]).
pub async fn discover(
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    revision: u32,
    target: &str,
) -> Result<Option<AvailableHost>, FetchError> {
    discover_after(source, keys, revision, target, None).await
}

/// Online upgrades use canonical host-v tags as an index to avoid fetching every
/// historical manifest on startup. Require the signed version to match the index.
/// With no baseline, discovery still scans all signed versions independent of tags.
pub async fn discover_after(
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    revision: u32,
    target: &str,
    current: Option<HostVersion>,
) -> Result<Option<AvailableHost>, FetchError> {
    if keys.is_empty() {
        return Err(FetchError::NoTrustedKeys);
    }
    let mut releases = source.list().await?;
    let tag_version = |r: &GithubRelease| HostVersion::parse(r.tag_name.strip_prefix(TAG_PREFIX)?);
    if let Some(current) = current {
        releases.retain(|r| tag_version(r).is_some_and(|v| v > current));
        releases.sort_by_key(|r| std::cmp::Reverse(tag_version(r)));
    }
    let mut scan = Scan::default();
    let mut best: Option<(HostVersion, AvailableHost)> = None;
    for release in releases.iter().filter(|r| eligible(r)) {
        let Some(verified) = scan.load(source, keys, release).await? else {
            continue;
        };
        // `load` validated it, so the version parses.
        let Some(version) = HostVersion::parse(&verified.manifest.version) else {
            continue;
        };
        if current.is_some() && Some(version) != tag_version(release) {
            continue;
        }
        if best.as_ref().is_some_and(|(chosen, _)| *chosen >= version) {
            continue;
        }
        let Some(wanted) = assets_for(&verified.manifest, revision, target) else {
            continue;
        };
        let assets: Option<Vec<(ManifestAsset, String)>> = wanted
            .into_iter()
            .map(|a| asset_url(verified.release, &a.name).map(|url| (a.clone(), url.to_string())))
            .collect();
        if let Some(assets) = assets {
            let available = AvailableHost {
                tag: verified.release.tag_name.clone(),
                manifest: verified.manifest,
                assets,
            };
            if current.is_some() {
                return Ok(Some(available));
            }
            best = Some((version, available));
        }
    }
    scan.finish()?;
    Ok(best.map(|(_, available)| available))
}

/// The tag and verified manifest of the first eligible release listing a file with this SHA-256.
/// Errors as [`discover`] does when nothing could be verified.
pub async fn find_by_sha256(
    source: &dyn ReleaseSource,
    keys: &[[u8; 32]],
    sha256: &str,
) -> Result<Option<(String, HostManifest)>, FetchError> {
    if keys.is_empty() {
        return Err(FetchError::NoTrustedKeys);
    }
    let wanted = sha256.to_ascii_lowercase();
    let releases = source.list().await?;
    let mut scan = Scan::default();
    for release in releases.iter().filter(|r| eligible(r)) {
        let Some(verified) = scan.load(source, keys, release).await? else {
            continue;
        };
        if verified.manifest.assets.iter().any(|a| a.sha256 == wanted) {
            return Ok(Some((release.tag_name.clone(), verified.manifest)));
        }
    }
    scan.finish()?;
    Ok(None)
}

/// Counts what a pass over the eligible releases could verify.
#[derive(Default)]
struct Scan {
    eligible: bool,
    verified: bool,
}

impl Scan {
    async fn load<'a>(
        &mut self,
        source: &dyn ReleaseSource,
        keys: &[[u8; 32]],
        release: &'a GithubRelease,
    ) -> Result<Option<Verified<'a>>, FetchError> {
        self.eligible = true;
        let verified = load(source, keys, release).await?;
        self.verified |= verified.is_some();
        Ok(verified)
    }

    /// Host releases were there and none verified: that is not "nothing found".
    fn finish(&self) -> Result<(), FetchError> {
        if self.eligible && !self.verified {
            Err(FetchError::Unverifiable)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{AssetRole, sha256_hex};
    use crate::signature::{generate_keypair, sign};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const DARWIN: &str = "aarch64-apple-darwin";
    const LINUX: &str = "x86_64-unknown-linux-gnu";

    struct Fake {
        releases: Result<Vec<GithubRelease>, FetchError>,
        files: HashMap<String, Vec<u8>>,
        /// Requests made, listing included.
        requests: AtomicUsize,
    }

    impl ReleaseSource for Fake {
        fn list(&self) -> BoxFuture<'_, Result<Vec<GithubRelease>, FetchError>> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move { self.releases.clone() })
        }
        fn get<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, FetchError>> {
            self.requests.fetch_add(1, Ordering::Relaxed);
            Box::pin(async move { self.files.get(url).cloned().ok_or(FetchError::Status(404)) })
        }
        fn download<'a>(
            &'a self,
            _: &'a str,
            _: &'a Path,
            _: u64,
        ) -> BoxFuture<'a, Result<String, FetchError>> {
            Box::pin(async { Err(FetchError::Status(500)) })
        }
    }

    fn url(tag: &str, name: &str) -> String {
        format!("https://example.test/{tag}/{name}")
    }

    fn manifest_for(version: &str, revision: u32, targets: &[&str]) -> HostManifest {
        HostManifest {
            version: version.into(),
            build_id: None,
            protocol_revision: revision,
            assets: targets
                .iter()
                .map(|t| ManifestAsset {
                    target: (*t).into(),
                    role: AssetRole::Host,
                    name: format!("meerkat-host-{version}-{t}"),
                    size: 4,
                    sha256: sha256_hex(format!("{version}{t}").as_bytes()),
                })
                .collect(),
        }
    }

    struct World {
        fake: Fake,
        pkcs8: Vec<u8>,
        key: [u8; 32],
    }

    impl World {
        fn new() -> World {
            let (pkcs8, key) = generate_keypair().unwrap();
            World {
                fake: Fake {
                    releases: Ok(vec![]),
                    files: HashMap::new(),
                    requests: AtomicUsize::new(0),
                },
                pkcs8,
                key,
            }
        }

        /// Adds a release whose manifest is signed by `signer` (the world key when `None`).
        fn release(
            &mut self,
            tag: &str,
            manifest: &HostManifest,
            signer: Option<&[u8]>,
        ) -> GithubRelease {
            let bytes = serde_json::to_vec(manifest).unwrap();
            let sig = sign(signer.unwrap_or(&self.pkcs8), &bytes).unwrap();
            self.fake.files.insert(url(tag, MANIFEST_NAME), bytes);
            self.fake.files.insert(url(tag, SIGNATURE_NAME), sig);
            let mut names: Vec<String> = manifest.assets.iter().map(|a| a.name.clone()).collect();
            names.push(MANIFEST_NAME.into());
            names.push(SIGNATURE_NAME.into());
            GithubRelease {
                tag_name: tag.into(),
                draft: false,
                prerelease: false,
                assets: names
                    .into_iter()
                    .map(|name| GithubAsset {
                        browser_download_url: url(tag, &name),
                        name,
                        size: 4,
                    })
                    .collect(),
            }
        }
    }

    #[tokio::test]
    async fn discover_skips_bad_manifests_and_reports_rate_limit() {
        let mut w = World::new();
        let (other_key, _) = generate_keypair().unwrap();
        let bad_sig = w.release(
            "host-v0.5.0",
            &manifest_for("0.5.0", 3, &[DARWIN]),
            Some(&other_key),
        );
        let no_target = w.release("host-v0.4.0", &manifest_for("0.4.0", 3, &[LINUX]), None);
        let mut draft = w.release("host-v0.3.5", &manifest_for("0.3.5", 3, &[DARWIN]), None);
        draft.draft = true;
        let mut pre = w.release("host-v0.3.4", &manifest_for("0.3.4", 3, &[DARWIN]), None);
        pre.prerelease = true;
        let other_prefix = w.release("v0.3.3", &manifest_for("0.3.3", 3, &[DARWIN]), None);
        let wrong_revision = w.release("host-v0.3.2", &manifest_for("0.3.2", 2, &[DARWIN]), None);
        let good = w.release(
            "host-v0.3.0",
            &manifest_for("0.3.0", 3, &[DARWIN, LINUX]),
            None,
        );
        let older = w.release("host-v0.2.0", &manifest_for("0.2.0", 3, &[DARWIN]), None);
        w.fake.releases = Ok(vec![
            bad_sig,
            no_target,
            draft,
            pre,
            other_prefix,
            wrong_revision,
            good,
            older,
        ]);

        let found = discover(&w.fake, &[w.key], 3, DARWIN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.tag, "host-v0.3.0");
        assert_eq!(found.manifest.version, "0.3.0");
        assert_eq!(found.assets.len(), 1);
        assert_eq!(
            found.assets[0].0.name,
            "meerkat-host-0.3.0-aarch64-apple-darwin"
        );
        assert_eq!(
            found.assets[0].1,
            url("host-v0.3.0", "meerkat-host-0.3.0-aarch64-apple-darwin")
        );

        // no key trusts nothing: that is an error, not "nothing found"
        assert_eq!(
            discover(&w.fake, &[], 3, DARWIN).await.unwrap_err(),
            FetchError::NoTrustedKeys
        );
        // nothing for another revision
        assert!(
            discover(&w.fake, &[w.key], 9, DARWIN)
                .await
                .unwrap()
                .is_none()
        );

        w.fake.releases = Err(FetchError::RateLimited);
        assert_eq!(
            discover(&w.fake, &[w.key], 3, DARWIN).await.unwrap_err(),
            FetchError::RateLimited
        );
    }

    #[tokio::test]
    async fn discover_uses_the_signed_version_not_the_tag() {
        let mut w = World::new();
        // tag claims 9.9.9 but the signed manifest says 0.3.0
        let rel = w.release("host-v9.9.9", &manifest_for("0.3.0", 3, &[DARWIN]), None);
        w.fake.releases = Ok(vec![rel]);
        let found = discover(&w.fake, &[w.key], 3, DARWIN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.manifest.version, "0.3.0");
    }

    #[tokio::test]
    async fn discover_skips_invalid_manifests_and_missing_release_assets() {
        let mut w = World::new();
        // signed but inconsistent: asset name disagrees with its target
        let mut broken = manifest_for("0.5.0", 3, &[DARWIN]);
        broken.assets[0].name = "meerkat-host-0.5.0-x86_64-unknown-linux-gnu".into();
        let r_broken = w.release("host-v0.5.0", &broken, None);
        // valid manifest, but the release does not carry the listed file
        let mut r_missing = w.release("host-v0.4.0", &manifest_for("0.4.0", 3, &[DARWIN]), None);
        r_missing
            .assets
            .retain(|a| !a.name.starts_with("meerkat-host-0.4.0"));
        // manifest asset missing entirely
        let mut r_no_manifest =
            w.release("host-v0.3.9", &manifest_for("0.3.9", 3, &[DARWIN]), None);
        r_no_manifest.assets.retain(|a| a.name != MANIFEST_NAME);
        let good = w.release("host-v0.3.0", &manifest_for("0.3.0", 3, &[DARWIN]), None);
        w.fake.releases = Ok(vec![r_broken, r_missing, r_no_manifest, good]);
        let found = discover(&w.fake, &[w.key], 3, DARWIN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.tag, "host-v0.3.0");
    }

    #[tokio::test]
    async fn find_by_sha256_returns_the_first_verified_match() {
        let mut w = World::new();
        let (other_key, _) = generate_keypair().unwrap();
        let m = manifest_for("0.3.0", 3, &[DARWIN]);
        let wanted = m.assets[0].sha256.clone();
        // an unsigned-by-us release listing the same hash must not count
        let forged = w.release("host-v0.9.0", &m, Some(&other_key));
        let real = w.release("host-v0.3.0", &m, None);
        w.fake.releases = Ok(vec![forged, real]);
        let (tag, manifest) = find_by_sha256(&w.fake, &[w.key], &wanted)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (tag.as_str(), manifest.version.as_str()),
            ("host-v0.3.0", "0.3.0")
        );
        assert!(
            find_by_sha256(&w.fake, &[w.key], &"f".repeat(64))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn without_trusted_keys_nothing_is_fetched() {
        let mut w = World::new();
        let rel = w.release("host-v0.3.0", &manifest_for("0.3.0", 3, &[DARWIN]), None);
        let wanted = rel.assets[0].name.clone();
        w.fake.releases = Ok(vec![rel]);
        assert_eq!(
            discover(&w.fake, &[], 3, DARWIN).await.unwrap_err(),
            FetchError::NoTrustedKeys
        );
        assert_eq!(
            find_by_sha256(&w.fake, &[], &wanted).await.unwrap_err(),
            FetchError::NoTrustedKeys
        );
        assert_eq!(w.fake.requests.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn releases_none_of_which_verify_are_reported() {
        let mut w = World::new();
        let (other_key, _) = generate_keypair().unwrap();
        let m = manifest_for("0.3.0", 3, &[DARWIN]);
        let wanted = m.assets[0].sha256.clone();
        let forged = w.release("host-v0.3.0", &m, Some(&other_key));
        let mut unsigned = w.release("host-v0.2.0", &manifest_for("0.2.0", 3, &[DARWIN]), None);
        unsigned.assets.retain(|a| a.name != SIGNATURE_NAME);
        w.fake.releases = Ok(vec![forged, unsigned]);
        assert_eq!(
            discover(&w.fake, &[w.key], 3, DARWIN).await.unwrap_err(),
            FetchError::Unverifiable
        );
        assert_eq!(
            find_by_sha256(&w.fake, &[w.key], &wanted)
                .await
                .unwrap_err(),
            FetchError::Unverifiable
        );
        // No Host release at all is not an error: nothing was found.
        w.fake.releases = Ok(vec![]);
        assert_eq!(discover(&w.fake, &[w.key], 3, DARWIN).await, Ok(None));
        assert_eq!(find_by_sha256(&w.fake, &[w.key], &wanted).await, Ok(None));
    }

    #[tokio::test]
    async fn upgrade_skips_old_manifests_and_stops_at_newest_signed_match() {
        let mut w = World::new();
        let older = w.release("host-v0.9.0", &manifest_for("0.9.0", 3, &[DARWIN]), None);
        let wrong = w.release("host-v0.12.0", &manifest_for("0.3.0", 3, &[DARWIN]), None);
        let latest = w.release("host-v0.10.0", &manifest_for("0.10.0", 3, &[DARWIN]), None);
        w.fake.releases = Ok(vec![older, wrong, latest]);
        let found = discover_after(&w.fake, &[w.key], 3, DARWIN, HostVersion::parse("0.8.0"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.manifest.version, "0.10.0");
        assert_eq!(w.fake.requests.load(Ordering::Relaxed), 5);
        assert!(
            discover_after(&w.fake, &[w.key], 3, DARWIN, HostVersion::parse("0.12.0"))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(w.fake.requests.load(Ordering::Relaxed), 6);
    }

    #[tokio::test]
    async fn discover_takes_the_highest_signed_version_of_the_revision() {
        let mut w = World::new();
        let (other_key, _) = generate_keypair().unwrap();
        // GitHub's order is by date, not by version: a patch to an older line can be newest.
        let patch = w.release("host-v0.3.1", &manifest_for("0.3.1", 3, &[DARWIN]), None);
        let newest = w.release("host-v0.10.0", &manifest_for("0.10.0", 3, &[DARWIN]), None);
        let middle = w.release("host-v0.9.0", &manifest_for("0.9.0", 3, &[DARWIN]), None);
        let other_revision = w.release("host-v0.11.0", &manifest_for("0.11.0", 2, &[DARWIN]), None);
        let forged = w.release(
            "host-v0.12.0",
            &manifest_for("0.12.0", 3, &[DARWIN]),
            Some(&other_key),
        );
        let other_target = w.release("host-v0.13.0", &manifest_for("0.13.0", 3, &[LINUX]), None);
        w.fake.releases = Ok(vec![
            patch,
            newest,
            forged,
            middle,
            other_revision,
            other_target,
        ]);
        let found = discover(&w.fake, &[w.key], 3, DARWIN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (found.tag.as_str(), found.manifest.version.as_str()),
            ("host-v0.10.0", "0.10.0")
        );
        assert_eq!(
            found.assets[0].1,
            url("host-v0.10.0", "meerkat-host-0.10.0-aarch64-apple-darwin")
        );
    }

    /// Live smoke test against the public API; needs the network.
    #[tokio::test]
    #[ignore]
    async fn live_github() {
        let releases = GithubSource.list().await.unwrap();
        println!("{} releases", releases.len());
    }
}
