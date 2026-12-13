# Vendored dependencies

## GPUI 0.3.0

Imported from the official [Zed GPUI crate](https://crates.io/crates/gpui/0.3.0)
at revision `531fd5df2f7fb9c6f8406f885c5254dfa5755ba9`. The crates.io archive
has SHA-256 `92c8921628e3982138048a3f759d156040a440ca299c99977a8472e4c311035c`.
The [Apache 2.0 license](gpui/LICENSE-APACHE) is retained. The workspace
lockfile governs this source patch and the upstream platform crates.

Meerkat carries these patches forward from its previous GPUI snapshot:

- Roll back accessibility nodes, focus, and action registrations when `List`
  retries prepaint. The checkpoint allocates only when accessibility is active.
- Use the known height for width-filling desktop history rows, avoiding sample
  row layout and retaining consistent scroll geometry.
- Preserve frame requests made during a borrowed App, present changing macOS
  geometry at display cadence, and process Windows moves and hit tests without
  unnecessary layout invalidation.
- Expose platform frame requests to the headless Desktop frame-pacing regression.

The upstream macOS platform now checks notification availability for
unbundled processes.

```sh
cargo test -p meerkat --test gpui_a11y --test gpui_frame_pacing
```

## iroh 1.7.0

The published crates.io package has SHA-256
`1a77268a1eee8cc08d4379f5ec1fb141ed801e8d3b002cd2eaa339505dcb0359`
from upstream revision `21eba9a79aacee3542db5ca2e820c8414e36f26f`.
The package is dual-licensed MIT or Apache-2.0, with an additional
[BSD notice](iroh/LICENSE-BSD3) for Tailscale-derived code. The endpoint builder accepts a
TLS configuration keyed by the exact HTTPS origin (scheme, host, port). The relay actor selects it
when opening the WebSocket and measuring HTTPS latency, including dynamically discovered relays. A scoped
connection bypasses HTTPS proxies to keep its private CA confined to the
specified server. Other services, including QAD, use the upstream defaults.
