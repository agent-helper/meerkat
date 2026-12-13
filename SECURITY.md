# Security Policy

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Instead, report them privately via GitHub Security Advisories:
https://github.com/agent-helper/meerkat/security/advisories/new

Include as much of the following as possible:

- Affected component (`desktop`, `host`, `ios`, `connectivity-server`, or protocol)
- Version or commit SHA
- Reproduction steps or proof of concept
- Potential impact and any suggested mitigation

We will acknowledge receipt and work with you on a coordinated fix and disclosure timeline.

## Security Model & Trust Boundaries

Meerkat executes coding agents on your own machines (`meerkat-host`) and connects clients over local IPC or end-to-end encrypted Iroh QUIC transport:

- **Host execution boundary**: Agents run under the OS account running `meerkat-host`. Remote access is disabled by default and requires explicit one-time pairing (`meerkat-host pair --enable-remote`).
- **Device identity & roles**: Paired devices authenticate using P-256 device keys (stored in macOS Keychain / Windows Credential Manager / iOS Keychain) bound to Iroh `EndpointId`s. Roles (`owner` vs `controller`) are enforced authoritatively by the Host and can be revoked per device (`meerkat-host devices revoke <id>`).
- **Trusted folders**: Remote workspace Git and file operations are restricted to directories explicitly added to the Host's trusted folder list on the Host machine (`meerkat-host trust add`).
- **Relay boundary**: When using `connectivity-server`, traffic remains end-to-end encrypted by Iroh QUIC; the relay forwards ciphertext only and does not store session content or private keys.
- **Logs & issue reports**: Before sharing logs, remove pairing links, credentials, private CA keys, and sensitive session contents.

For protocol details, see [Communication Architecture](docs/architecture/communication.md) and [Connectivity v1](docs/protocol/connectivity-v1.md).
