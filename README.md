English · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork is a lightweight, low-latency peer-to-peer voice chat app for gaming. Join with an invite link or scan a room QR code in Bork on your phone. No account is needed, and calls work offline on a LAN.

Bork prioritizes voice traffic and aims to keep calls clear, stable, and responsive while leaving CPU, GPU, and memory resources available for your game.

## Architecture

- [bork-core](crates/bork-core/) handles invites, room state, and the [session protocol](openspec/specs/session-protocol/spec.md). The host supplies the clock and I/O.
- [bork-engine](crates/bork-engine/) manages networking, devices, and files. [bork-media](crates/bork-media/) handles Opus, audio processing, and mixing.
- The [desktop client](crates/bork-desktop/) uses egui and wgpu on Windows, macOS, and Linux.
- [Android and iOS](mobile/) share a Kotlin Multiplatform model and call the same Rust engine through [UniFFI](crates/bork-ffi/). Android uses Compose with Material 3. iOS uses SwiftUI and UIKit.
- The optional [tracker](tracker/) helps peers discover each other. It never relays media.

## Development

Desktop builds use stable Rust (edition 2024), CMake, a C/C++ toolchain, and the platform SDK. [CI](.github/workflows/build-release.yml) uses Rust 1.98.1.

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[Mobile builds](AGENTS.md#移动端) use `make android` and `make ios`.

[Developer guide](AGENTS.md#开发) · [Specifications](openspec/specs/) · [Release workflow](scripts/release/README.md)
