# Release & Packaging Guide

This document is for maintainers building signed desktop packages, standalone Host binaries, and connectivity relay releases.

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

`Desktop CI` ([.github/workflows/desktop.yml](../.github/workflows/desktop.yml)) and `Host Release` ([.github/workflows/host-release.yml](../.github/workflows/host-release.yml)) sign and notarize macOS builds using [scripts/ci_sign_macos.sh](../scripts/ci_sign_macos.sh). Configure the following repository secrets before running those workflows:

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
