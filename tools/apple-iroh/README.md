# Meerkat Apple iroh package

Local-only SwiftPM package for the exact upstream FFI 1.2.0 commit and core 1.7.0 recorded in [versions.json](versions.json). It applies the preserved [exporter/cancellation patch](patches/iroh-ffi.patch), the additive [private DNS/single-bind patch](patches/iroh-ffi-private-dns.patch), the [bulk-stream prerequisite patch](patches/iroh-ffi-bulk-streams.patch), then the additive [multi-relay address patch](patches/iroh-ffi-multi-relay.patch). The manifest also includes relay trust patches and the [iroh 1.7 update](patches/iroh-ffi-iroh-1.7.patch). Apply all patches in manifest order using the build script.

## Build on an Apple Silicon Mac

Use full Xcode, Rust with rustup, and Python 3.12 or newer. From the repository root:

```sh
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
rustup target add aarch64-apple-ios
python3 tools/apple-iroh/build.py --bootstrap
```

Bootstrap fetches the pinned upstream Git commit, verifies the source lockfile and patch checksums, and fetches locked Cargo dependencies for both targets. Compilation and binding generation then run offline. The output manifest records the compiler and Xcode versions used.

## Build from an existing offline checkout

From the repository root:

```sh
python3 tools/apple-iroh/build.py --source /path/to/existing/iroh-ffi-checkout
swift test --package-path tools/apple-iroh
python3 -m unittest discover -s tools/apple-iroh/Tests -p 'test_*.py'
```

The checkout HEAD must match the pinned commit. Working tree changes are ignored: the script archives the commit, verifies the original Cargo.lock and every patch checksum, and applies them in a generated isolated source directory. The source checkout is never edited. Rust targets `aarch64-apple-darwin` (host) and `aarch64-apple-ios` must already be installed, and dependency archives must already be cached.

In offline mode all Cargo commands are `--locked --offline`; `CARGO_NET_OFFLINE=true` also covers UniFFI subprocesses. UniFFI uses its supported `--metadata-no-deps` option: this FFI defines its types in the same namespace, and binding generation need not resolve uncached crates for unrelated platforms. Offline mode requires the dependency archives in the local Cargo cache. Missing inputs fail the build.

`--prepare-only` validates pins and creates source without compiling. Optional `--cargo-target-dir /path/to/cache` reuses a compiler cache; the final package has no dependency on that path. Without it the existing repository-root `target/` is reused. Debug metadata/generator builds disable debug info and incremental compilation to limit cache size. Neither option weakens input checks. Host build/run commands explicitly select `aarch64-apple-darwin` and consume only its target-qualified debug/release outputs, overriding inherited `CARGO_BUILD_TARGET` and Cargo `build.target`; stale unqualified cache files are never used.

## Outputs and linkage

Generated, ignored outputs:

- `Artifacts/Iroh.xcframework`: release static libraries for macOS arm64 and iOS device arm64, matching C header and module map.
- `Artifacts/Swift/MeerkatIroh/iroh_ffi.swift`: generated from the same patched build using pinned UniFFI.
- `Artifacts/build-manifest.json`: input pins, toolchains, every output's SHA-256 and byte size.
- `Artifacts/Licenses/LICENSE-MIT` and `LICENSE-APACHE`: upstream dual-license texts copied with distribution artifacts.
- `Build/`: generated source and header staging; Cargo uses the existing repository-root `target/` by default.

Bindings and both binary slices stage under one artifact directory. Publication begins only after both builds, generation and manifest succeed; a failed directory rename restores the prior set. An interrupted publication may leave the package absent (fail closed), with its previous complete set retained for recovery in `Build/artifacts-previous`; inspect that directory before retrying.

The debug dylib is used only as local UniFFI metadata input. The XCFramework contains static `.a` libraries, and SwiftPM links those with Network/SystemConfiguration and macOS CoreWLAN. There is no remote binary fallback, machine-local library search path, or `-liroh_ffi` selection that could accidentally link a development dylib. If the artifact is absent, SwiftPM fails until the source build is run.

MeerkatKit consumes the local `MeerkatIroh` product. The generated C module remains `iroh_ffiFFI`. Do not mix these bindings with the official unpatched XCFramework or historical exporter-only bindings. Generated binaries are intentionally not committed; CI/distribution must build them from these inputs or distribute the resulting package files plus manifest and licenses together. Hashes describe produced artifacts; byte-identical outputs across different build roots/toolchains are not claimed.

The generated wrapper target uses Swift 5 language mode, matching the pinned upstream package: UniFFI 0.31.2's generated async callback bridge does not compile under Swift 6 strict concurrency. The package tests use Swift 6. This does not certify the generated callback bridge's concurrency safety; product code must enforce its own ownership and cancellation rules.

Only these two architectures are packaged now. No Simulator/UI validation is implied. Intel macOS, Simulator and Catalyst slices require explicit target additions and validation.

## Explicit TLS root for isolated relay verification

The [relay CA patch](patches/iroh-ffi-relay-ca.patch) adds optional `EndpointOptions(relayCaDer:)`. Absent preserves the preset trust policy. A provided DER trust root replaces the endpoint's external TLS roots and leaves standard certificate-chain and URL hostname or IP verification active. The root applies to the whole endpoint, including relays inserted later. The isolated fixture retains this endpoint-wide option. Product imports use the [origin-scoped roots patch](patches/iroh-ffi-origin-roots.patch) and the [vendored Iroh core](../../vendor/README.md). The build pins its source digest in the manifest. The relay handshake and HTTPS latency probe look up the imported root by relay URL, including the port. Other origins keep their normal verifier.

## Required private endpoint options

Use explicit `preset: presetMinimal()`, `disablePortMapping: true`, `systemDnsOnly: true`, `singleBind: true` with `bindAddr`, explicit secret key and ALPN, and `RelayMode.disabled()` or an explicit custom relay map. Upstream-compatible defaults remain unchanged; absent options are not private-product defaults. `systemDnsOnly` installs the same system-resolver/no-fallback policy used by the Rust production core. `singleBind` clears default IP transports before applying the required `bindAddr`, preventing an additional default IPv6 wildcard listener. Missing `bindAddr` and occupied fixed UDP ports fail; false preserves upstream behavior. Socket release requires closing and releasing endpoint owners.

Use `CancellationHandle` with Swift task cancellation handlers around `connectCancellable`, `openBiCancellable`, `readCancellable`, `readExactCancellable` and `writeAllCancellable`. Explicit token cancellation throws typed `IrohErrorKind.cancelled`; do not parse error text. Cancellation of a partial frame is terminal. `readCancellable(sizeLimit:cancel:)` accepts 1...65536, allocates only after mutex admission, and returns empty only for clean FIN. Reset and other stream failures throw. After reading a resource terminal result, call with sizeLimit 1: nonempty means trailing data. Cancelling an admitted read sends STOP_SENDING on that receive half; cancelling a mutex waiter leaves its owner alone. Cancel blocked read/write tokens before awaiting stop/reset on the same stream. `openBiCancellable(cancel:)` cancels exhausted stream-credit waits without closing the connection.

Optional `EndpointOptions.transport: EndpointTransportOptions?` applies QUIC limits before binding. Its optional fields are `maxConcurrentBidi: UInt32?`, `maxConcurrentUni: UInt32?`, `streamReceiveWindow: UInt64?`, `receiveWindow: UInt64?`, and `sendWindow: UInt64?`. Nil preserves core defaults (absent transport preserves the preset); explicit zero uni is valid. Receive windows must fit QUIC VarInt (at most 2^62−1); sendWindow uses the core's full UInt64 range. Stream counts are UInt32, within QUIC's representable range. The required product configuration is 5 bidi, 0 uni, 1048576 stream receive bytes, and 8388608 connection receive/send bytes. These transport limits do not establish the product's total memory budget or enable resource capabilities.

Packaged Swift tests exercise the generated Swift/static-library ABI for clean FIN, trailing data, reset, bounded reads, typed cancellation including mutex waiting, credit exhaustion and control-stream survival. Rust patch tests additionally observe send-window admission and independent stream/connection receive-window backpressure, plus the existing pending-read/write/dial/socket regressions. TLS exporter and path callbacks remain available; product auth/session ownership and framing live outside this package.

The DNS regression uses real loopback DNS servers: a positive control queries the configured fallback, the private resolver makes no fallback query when primary DNS is absent, and configured primary DNS still returns an A record. This validates resolver behavior, not a complete process-wide network audit. The Task5 zero-public-egress observation gate remains BLOCKED; no global firewall or system resolver changes are performed.

## Explicit multi-relay peer hints

Use `try EndpointAddr.fromParts(id:relayUrls:addresses:)` to pass every validated explicit relay hint to **one** address and one existing `connectCancellable` call. The throwing constructor validates all generic relay URLs and socket addresses; product-specific URL restrictions belong to the caller. `relayUrls() -> [String]` returns the complete list. Input order is retained by the FFI object; conversion to/from the Rust core preserves every relay in its canonical, deduplicated transport-address set. Binding identity, ALPN and authentication ownership are unchanged.

The existing `EndpointAddr(id:relayUrl:addresses:)` constructor remains nonthrowing and compatible, with deferred core conversion validation. `relayUrl() -> String?` remains the single-relay view and returns the first hint when multiple are present. Use `relayUrls()` when retaining or forwarding an address. Rust source tests exercise both core conversion directions and malformed URLs, and packaged Swift tests exercise the generated constructor/accessors against the static library. These tests establish full hint propagation; actual relay failover still requires a network acceptance test.
