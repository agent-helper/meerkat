# Contributing to Meerkat

Thank you for your interest in contributing to Meerkat!

## Getting Started

### Prerequisites

- **Rust** toolchain supporting Rust 2024 edition (`rustfmt`, `clippy`)
- **macOS** (recommended for desktop development) with Xcode Command Line Tools, or **Windows** for Windows desktop/Host development
- **Python 3** (for doc link checks and helper scripts)
- **Xcode 26.4+** (only required for `ios/` development; see [ios/README.md](ios/README.md))

### Isolated Development Environment (`Meerkat Dev`)

Debug builds of both `meerkat` (desktop) and `meerkat-host` automatically use an isolated **Meerkat Dev** config/data tree, service identity, and local IPC endpoint, so you can develop alongside a release installation without touching your daily Host service or paired devices.

Run Host and desktop in two terminals:

```sh
# Terminal 1
cargo run -p meerkat-host-cli -- serve

# Terminal 2
cargo run
```

For completely disposable test state, pass the same `--config-dir` to both:

```sh
cargo run -p meerkat-host-cli -- serve --config-dir /tmp/meerkat-dev --no-login-env
cargo run -- --config-dir /tmp/meerkat-dev
```

## Architecture Guardrails

- `crates/meerkat-host` must not depend on GUI libraries (`gpui`, `gpui-kit`, `tray-icon`, `muda`, `objc2-app-kit`, etc.).
- Desktop interacts with the Host strictly over the versioned `/v1` protocol (`meerkat-client`); it does not run the Host in-process.
- Keep `vendor/` patches minimal and documented in [vendor/README.md](vendor/README.md).
- Do not hand-edit generated protobuf files or generated icon assets; use the scripts in `scripts/`.

## Checks Before Opening a Pull Request

Run the checks relevant to your change (full Rust workspace check):

```sh
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Additional checks when applicable:

- **IPC framing feature**:
  ```sh
  cargo test -p meerkat-protocol --features ipc
  cargo clippy -p meerkat-protocol --features ipc --all-targets -- -D warnings
  ```
- **Desktop diagnostics feature**:
  ```sh
  cargo clippy -p meerkat --features diagnostics --all-targets -- -D warnings
  ```
- **Protobuf changes (`proto/`)**:
  ```sh
  bash scripts/gen_proto.sh
  bash scripts/check_proto.sh
  ```
  Commit the regenerated Rust and Swift outputs alongside `.proto` changes.
- **Documentation changes**:
  ```sh
  python3 scripts/check_doc_links.py
  ```
- **iOS changes**: See [ios/README.md](ios/README.md).

## Commit & Pull Request Guidelines

- Use [Conventional Commits](https://www.conventionalcommits.org/) with English descriptions, e.g.:
  - `feat(desktop): add keyboard shortcut for workspace sync`
  - `fix(host): recover session after reconnect`
  - `docs(readme): clarify Windows Beta status`
- Common scopes: `desktop`, `host`, `ios`, `relay`, `protocol`, `monorepo`, `docs`.
- For large features or protocol changes, open an issue to discuss the design before submitting a PR.
- Keep PRs focused and include how you verified the change.

## License

By contributing to Meerkat, you agree that your contributions will be licensed under the repository's [Sustainable Use License 1.0](LICENSE) (`SUL-1.0`).
