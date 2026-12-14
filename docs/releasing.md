# Release & Packaging Guide

This document is for maintainers building signed desktop packages, standalone Host binaries, and connectivity relay releases.

## Shared release signing

Push a release tag on the reviewed commit. The suffix must match the version in the listed Cargo.toml. Manual Desktop and Relay runs remain build checks.

| Tag | Version source | Published packages |
| --- | --- | --- |
| `desktop-v<version>` | `desktop/Cargo.toml` | macOS arm64 DMG and ZIP, Windows x64 installer |
| `host-v<version>` | `host/Cargo.toml` | Host binaries, hook, signed manifest and Windows installer |
| `relay-v<version>` | `connectivity-server/Cargo.toml` | Linux x64 tarball with the executable and deploy directory |

All publish jobs use the GitHub environment `release`. Store the single-line Base64 PKCS#8 Ed25519 private key in its `MEERKAT_RELEASE_KEY` secret. See [key management](../host/README.md#发布签名密钥). Apple code signing and notarization use separate credentials.

Allow only tag patterns `desktop-v*`, `host-v*` and `relay-v*` on the environment. Any workflow running on a matching ref can request this environment. Restrict release tag creation and updates to trusted maintainers or require deployment review. Signing runs in a fresh job without build caches. Only the signing step receives the key. Verification uses the embedded public key before upload.

## Verify a package

Download the original Desktop package, Relay archive or Windows Host installer and its adjacent `.sig`. Keep both filenames unchanged. With a trusted copy of `meerkat-release`, run e.g. `meerkat-release verify-asset meerkat-relay-0.1.0-linux-x64.tar.gz`. For standalone Host binaries and the hook, use the [Host manifest verification procedure](../host/README.md#离线验证-linux-下载).

Alternatively, use OpenSSL 3 on Linux with the public key hex obtained independently from a trusted maintainer. The detached Ed25519 signature covers the lowercase SHA-256 digest, two spaces, the original basename and a newline. From the download directory run:

```sh
set -eu
file=meerkat-relay-0.1.0-linux-x64.tar.gz
tmp=$(mktemp -d)
trap 'rm -f "$tmp/pub.der" "$tmp/checksum"; rmdir "$tmp"' EXIT
printf '302a300506032b6570032100%s' "${PUBLIC_KEY_HEX:?set the trusted 64-digit public key}" | xxd -r -p > "$tmp/pub.der"
sha256sum "$file" > "$tmp/checksum"
openssl pkeyutl -verify -pubin -keyform DER -inkey "$tmp/pub.der" -rawin -in "$tmp/checksum" -sigfile "$file.sig"
```

## Desktop Packaging

Install `cargo-packager` (pinned to `0.11.8`):

```sh
cargo install cargo-packager --locked --version 0.11.8
cargo packager --release
```

Output artifacts are written to `dist/`. Before packaging, `scripts/build_desktop.sh` builds the standalone Host (`--profile host`) and rebuilds the normal desktop release binary (without `diagnostics`). On Windows, the installer also bundles the hook helper (`meerkat-hook.exe`).

Local builds use ad-hoc signing (`signing-identity = "-"` in [desktop/Cargo.toml](../desktop/Cargo.toml)) and are not notarized.

## macOS Developer ID Signing & Notarization

For outside-App-Store distribution on macOS, export your `Developer ID Application` certificate identity and sign using [scripts/sign_macos_dmg.sh](../scripts/sign_macos_dmg.sh). The script enables Hardened Runtime and secure timestamps on both the bundled `meerkat-host` binary and `Meerkat.app`, then signs the resulting DMG.

```sh
export MEERKAT_DEVELOPER_ID="Developer ID Application: <Your Name or Org> (<TEAM_ID>)"
cargo packager -p meerkat --release --formats app
bash scripts/sign_macos_dmg.sh dist/Meerkat.app dist/Meerkat-release.dmg
```

One-time notarization credential setup (stores credentials in your macOS Keychain):

```sh
xcrun notarytool store-credentials meerkat-notary \
  --team-id "<TEAM_ID>" \
  --apple-id "<your-apple-id>"
```

Submit, staple, and validate each release DMG:

```sh
xcrun notarytool submit dist/Meerkat-release.dmg --keychain-profile meerkat-notary --wait
xcrun stapler staple dist/Meerkat-release.dmg
xcrun stapler validate dist/Meerkat-release.dmg
```

### GitHub Actions Secrets

`Desktop CI` ([.github/workflows/desktop.yml](../.github/workflows/desktop.yml)) and `Host Release` ([.github/workflows/host-release.yml](../.github/workflows/host-release.yml)) sign and notarize macOS builds using [scripts/ci_sign_macos.sh](../scripts/ci_sign_macos.sh). Set all six secrets below in **Settings → Environments → release** alongside `MEERKAT_RELEASE_KEY`. The [macOS signing job](../.github/workflows/sign-macos.yml) runs on a fresh runner for matching Desktop and Host tags. Only the signing step receives Apple credentials. Manual Desktop CI produces an ad-hoc app ZIP. The publisher signs only the notarized macOS artifacts with Ed25519. Relay does not invoke Apple signing.

| Secret | Description |
| --- | --- |
| `MACOS_CERTIFICATE_P12_BASE64` | Base64-encoded `.p12` containing the Developer ID Application certificate and private key |
| `MACOS_CERTIFICATE_PASSWORD` | Password used when exporting the `.p12` file |
| `MEERKAT_DEVELOPER_ID` | Full certificate identity string, e.g. `Developer ID Application: <Org> (<TEAM_ID>)` |
| `APPLE_ID` | Apple ID email used for notarization |
| `APPLE_TEAM_ID` | 10-character Apple Developer Team ID |
| `APPLE_APP_SPECIFIC_PASSWORD` | App-specific password for the notarization Apple ID |

Optional repository variables for embedding a default Iroh relay in release builds:

- `MEERKAT_DEFAULT_RELAY_URL` — HTTPS origin of the default relay.
- `MEERKAT_DEFAULT_RELAY_QAD_PORT` — Optional UDP QAD port (`1`–`65535`).

## Standalone Host & Connectivity Server Builds

The Host service and connectivity server use dedicated Cargo profiles with `panic = "unwind"` (unlike desktop's `panic = "abort"`):

```sh
cargo build -p meerkat-host-cli --profile host --locked
cargo build -p meerkat-connectivity-server --profile relay --locked
```

Binaries are written to `target/host/` and `target/relay/`.

Pushing a `host-v<version>` tag triggers [host-release.yml](../.github/workflows/host-release.yml), which builds and signs standalone Host artifacts for Linux x86_64, macOS arm64, and Windows x64, along with `meerkat-host-manifest.json` and its signature.
