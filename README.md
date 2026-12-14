# Meerkat

English | [简体中文](README.zh-CN.md)

**Meerkat is a native coding agent client that lets you manage Claude Code, Codex, Google Antigravity, and other agents running on your own computers and servers from your desktop or iPhone over fast, end-to-end encrypted P2P connections.**

When running multiple tasks in parallel, you can monitor progress side by side on your desktop and jump straight to sessions waiting for approval or input. Step away from your desk and continue handling them on your iPhone. Agents always run on their respective hosts, and session history stays on those machines.

## Features

- **Multi-agent sessions**: Create, resume, and fork sessions in one interface; inspect streaming output and tool calls; approve actions, answer prompts, or interrupt runs. Currently integrates Claude Code, Codex, and Google Antigravity (via `agy acp`). Capabilities depend on the underlying agent runtime.
- **Tasks keep running when you close the client**: Agents are managed by the standalone **Meerkat Host** service. Closing the desktop or mobile client leaves running tasks intact so you can reconnect anytime.
- **Mission Control**: A dedicated overview on desktop that surfaces sessions waiting for attention or recently finished, with keyboard navigation to jump right in.
- **Parallel workspace & history**: Side-by-side tabs and split panes, cross-host project workspaces, history search, and isolated Git worktree sessions.
- **Project files & Git**: Browse local or remote workspace files, inspect Git commit history and per-file diffs, and sync branches or local patches across hosts.
- **GitHub integration**: Browse repository issues (including upstream) via the host's `gh` CLI and spin up session drafts directly.
- **Multi-host control**: Desktop connects simultaneously to your local host and multiple remote hosts. iPhone pairs via QR code to switch between and control your paired hosts.
- **Direct-first, end-to-end encrypted P2P**: Built on Iroh QUIC with UDP hole punching for low-latency direct connections, falling back to an optional self-hosted relay when needed. Session traffic is always end-to-end encrypted—relays only forward ciphertext.
- **Native desktop companion**: Built with Rust and GPUI Kit (no WebView), with a native system tray and an optional customizable desktop sprite.
- **Hardware companion**: Connects over Bluetooth to [Hey Buddy](https://github.com/agent-helper/hey-buddy) (ESP32 companion) to display session status and handle approvals.

Meerkat reuses each agent's own models, tools, and permission mechanisms. Install and sign in to your chosen agent CLIs on the **Host machine** before use.

GitHub queries use the `gh` CLI authenticated under the Host's OS account (`gh auth login`). Before remote devices access a workspace, add the directory to the Host's [trusted folders](host/README.md#工作区的受信任文件夹).

## Architecture

[![Meerkat communication topology: Desktop and iPhone clients connect to Meerkat Host via local IPC on the same machine, or Iroh QUIC direct / optional relay remotely.](docs/architecture/communication-topology.png)](docs/architecture/communication-topology.svg)

**Sessions are always owned and stored by the Host running the agent.** Desktop and iPhone act as control clients that stream state and send prompts, approvals, and interrupts. Agent processes, shell commands, and file edits always execute on the Host machine.

- **Same-machine IPC**: Unix Domain Socket (macOS) or Named Pipe (Windows) between the desktop app and the local Host service.
- **Remote P2P via Iroh**: Clients pair with a Host using a one-time invite link or QR code. Iroh probes network paths and uses UDP hole punching to establish an encrypted QUIC connection directly whenever possible.
- **Optional self-hosted relay**: When configured with `connectivity-server`, direct-unreachable peers fall back to WSS-relayed encrypted QUIC traffic without exposing plaintext or storing session data on the relay.

### Multi-Host Connection Flow

[![Meerkat multi-host connection example showing local IPC alongside direct Iroh QUIC and relayed connections to macOS, Windows, and Linux hosts.](docs/architecture/communication-example.png)](docs/architecture/communication-example.svg)

1. **Connect to relay** (when configured): Client and Host maintain WSS connections to the relay.
2. **Probe direct paths**: Both peers discover UDP paths and attempt hole punching.
3. **Select optimal path**: Traffic upgrades to direct QUIC/UDP when available, or stays relayed over WSS otherwise.

See [Communication Architecture](docs/architecture/communication.md) and [Connectivity Server Deployment](connectivity-server/deploy/README.md) for details.

## Platform Support

| Platform | Components | Status | Installation & Notes |
| --- | --- | --- | --- |
| macOS 15+ (Apple Silicon) | Desktop App, Host | Primary | Download the `.dmg` installer (bundles local Host). |
| Windows x64 | Desktop App, Host | Beta | Download `*-setup.exe` (bundles Host and hook helper). Core desktop and local Host tests pass; first-run installer, real login auto-start, and BLE companion are still being validated on hardware. |
| Linux x86_64 | Standalone Host (headless) | Available | Requires glibc 2.34+, runs as a `systemd --user` service. Install or upgrade via the shell script below. |
| iPhone (iOS 18+) | Mobile Client | Build from source | Build and sign with Xcode for your device; see [iOS README](ios/README.md#本地开发). |

Prebuilt desktop and Host installers are published on [GitHub Releases](https://github.com/agent-helper/meerkat/releases). Linux desktop, Android, and Web clients are not currently provided.

## Quick Start

For full setup instructions (including Linux server configuration, private CA relay deployment, and iPhone pairing), see the [Usage Guide](docs/usage.md).

### Desktop Client

1. Download the installer for your platform from [GitHub Releases](https://github.com/agent-helper/meerkat/releases) (or build from source below).
   - **macOS**: Open the `.dmg` and drag `Meerkat.app` to Applications.
   - **Windows**: Run `*-setup.exe`.
2. Launch Meerkat. On first run with local Host enabled, release builds automatically install and start the bundled Host service.
3. Install and sign in to your agent CLI(s) on the Host machine, then pick a host, project, and agent in Meerkat to start a session.

On macOS, closing the main window or pressing `⌘Q` keeps the tray icon and desktop companion running; choose **Quit Meerkat** from the tray menu to exit completely. By default, exiting the client leaves the Host service running.

### Standalone Host

Run the installer under the OS user account that runs your agents. On first run it registers and starts the user service with login auto-start; re-running prompts to upgrade.

**macOS (Apple Silicon) & Linux (x86_64)** (requires `curl`, Python 3 and OpenSSL 3+; on macOS use `brew install openssl@3`):

```sh
curl -fsSL https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.sh | sh
```

**Windows x64**: Download `Meerkat-Host-<version>-Windows-x64-Setup.exe` from a `host-v*` release (no admin rights required), or run in PowerShell with OpenSSL 3+ (Git for Windows in its default location or `openssl.exe` on PATH):

```powershell
& ([scriptblock]::Create((Invoke-WebRequest -UseBasicParsing https://raw.githubusercontent.com/agent-helper/meerkat/main/host/install.ps1).Content))
```

The scripts verify the Ed25519 signature on the release manifest and check each binary against both the signed SHA-256 and the GitHub asset digest before execution. See [Host README](host/README.md) for service management and offline installation.

### Pair a Remote Host or iPhone

1. On the machine running the Host, generate a one-time invite:
   - CLI: `meerkat-host pair --enable-remote`
   - macOS Desktop: **Settings → Hosts → Remote Control → Pair Remote Device**
2. Paste the invite link in another desktop client (**Settings → Hosts → Add Host…**) or scan the QR code from the iPhone app.
3. For cross-network access without a public domain, you can deploy a self-hosted relay with its built-in private CA; see [Connectivity Server Deployment](connectivity-server/deploy/README.md).

## Building from Source

Requirements: Rust toolchain (Rust 2024 edition), Cargo, and Xcode Command Line Tools on macOS.

```sh
git clone https://github.com/agent-helper/meerkat.git
cd meerkat
```

Run the Host and desktop client in two terminals:

```sh
# Terminal 1: foreground Host
cargo run -p meerkat-host-cli -- serve
```

```sh
# Terminal 2: desktop client
cargo run
```

Debug builds automatically use an isolated **Meerkat Dev** configuration tree, service identity, and local IPC endpoint so they can run side by side with a release installation. To isolate data explicitly, pass the same `--config-dir` to both:

```sh
cargo run -p meerkat-host-cli -- serve --config-dir /tmp/meerkat-dev --no-login-env
cargo run -- --config-dir /tmp/meerkat-dev
```

For installer packaging, macOS notarization, and release profiles, see the [Release & Packaging Guide](docs/releasing.md).

## Repository Structure

| Path | Description |
| --- | --- |
| [`desktop/`](desktop/) | Native Rust + GPUI Kit desktop client, tray, and desktop companion |
| [`host/`](host/) | Standalone Host service entrypoint and management CLI |
| [`crates/`](crates/) | Host core, agent adapters, client library, protobuf protocol, and shared crates |
| [`ios/`](ios/) | Native SwiftUI iPhone client and `MeerkatKit` |
| [`connectivity-server/`](connectivity-server/) | Self-hosted Iroh relay and deployment configs |
| [`proto/meerkat/v1/`](proto/meerkat/v1/) | Client–Host protobuf protocol definitions |
| [`docs/`](docs/) | Architecture, protocol specs, usage guides, and release docs |

## Contributing & Security

- Please read [CONTRIBUTING.md](CONTRIBUTING.md) for development setup, test commands, and pull request guidelines.
- Please read [SECURITY.md](SECURITY.md) for security boundaries and how to report vulnerabilities privately.
- Release notes are tracked in [CHANGELOG.md](CHANGELOG.md).

## Further Documentation

- [Usage Guide (ZH)](docs/usage.md)
- [Architecture & Protocol Index (ZH)](docs/architecture/README.md)
- [Communication Architecture & Encryption Boundaries (ZH)](docs/architecture/communication.md)
- [Claude Code Terminal Plugin (ZH)](docs/architecture/claude-link-plugin.md)
- [Roadmap (ZH)](docs/roadmap.md)
- [Release & Packaging Guide](docs/releasing.md)

## License

Meerkat's own code is licensed under the [Sustainable Use License 1.0](LICENSE) (SPDX: `SUL-1.0`), a **source-available** license (not an OSI-approved open source license).

You may use and modify Meerkat for personal, non-commercial, or internal business purposes. Distribution to others must be free of charge and strictly non-commercial. Third-party dependencies and vendored patches remain under their respective licenses (see [Third-party notices](THIRD_PARTY_NOTICES.md)).
