# Third-party notices

The [Meerkat license](LICENSE) covers Meerkat’s own work. The following notices identify selected third-party material distributed in this repository. See [vendored dependencies](vendor/README.md) for upstream revisions and local changes.

| Component | Source and notices |
|---|---|
| GPUI | Zed Industries · [Apache 2.0](vendor/gpui/LICENSE-APACHE) · [example image notice](vendor/gpui/examples/image/color.svg.LICENSE) |
| iroh | [MIT](vendor/iroh/LICENSE-MIT) or [Apache 2.0](vendor/iroh/LICENSE-APACHE), with a [BSD notice](vendor/iroh/LICENSE-BSD3) for Tailscale-derived code |
| Apple iroh bindings | [Build instructions](tools/apple-iroh/README.md) and [pinned sources](tools/apple-iroh/versions.json). The build copies upstream notices to the generated package’s `Artifacts/Licenses/` directory. |
| Claude Code SDK | Rust port of selected behavior from Anthropic’s Python SDK · [origin and scope](crates/claude-code-sdk/UPSTREAM.md) · [upstream MIT notice](crates/claude-code-sdk/LICENSE-MIT-UPSTREAM) |

## Agent icons

OpenAI Codex, Anthropic Claude Code and Google Antigravity marks identify the corresponding integrations. The [icon inventory](desktop/assets/agents/README.md) records where the originals came from and how the display assets were generated. Meerkat grants no rights to third-party marks. Check the respective owners’ terms before redistributing or modifying these assets.

For additional dependencies, consult the manifests and lockfiles for the components included in your distribution.
