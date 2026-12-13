# Changelog

All notable changes to Meerkat will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Native Rust + GPUI Kit desktop client for macOS (Apple Silicon) and Windows (x64 Beta) with multi-pane tabs, Mission Control, workspace files/Git view, and customizable desktop companion.
- Standalone `meerkat-host` service and CLI supporting macOS LaunchAgent, Windows Task Scheduler, and Linux `systemd --user`.
- Agent integrations for Claude Code, Codex, and Google Antigravity (`agy acp`), plus `meerkat-link` plugin for external Claude Code terminal sessions.
- End-to-end encrypted P2P connectivity via Iroh QUIC with optional self-hosted `meerkat-connectivity-server` relay and built-in private CA support.
- Native SwiftUI iPhone client (`ios/`) with QR pairing, session monitoring, approval handling, and message input.
- Bluetooth LE bridge for the Hey Buddy ESP32 hardware companion.
