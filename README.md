English · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork is a lightweight, low-latency peer-to-peer voice chat app for gaming. Join with an invite link or scan a room QR code in Bork on your phone. No account is needed, and calls work offline on a LAN.

[Room and private chats](openspec/specs/room-chat/spec.md) support text, photos and files. New members can sync recent room messages from online peers. Private chats stay between the two current participants. Leaving and rejoining gives you a new identity. Chat history lives in memory and disappears when everyone leaves.

[File](openspec/specs/file-transfer/spec.md) downloads start only after the recipient confirms where to save the file. Up to three room members can send you different pieces of the same file at once. While you’re in a room, Bork uses your upload bandwidth to share room files you sent or downloaded when other members request them. Bork can upload each piece as soon as it’s verified and written to disk, even before the download finishes. Bork may stop serving idle files to free resources. Private files stay between the two peers.

Bork prioritizes voice traffic and aims to keep calls clear, stable, and responsive while leaving CPU, GPU, and memory resources available for your game.

## Four-person call tests

**Voice processing** — Median latency from capture to playback readiness was **52 ms**, with 95% of matched speech segments ready within **57 ms**. We tested four synthetic voices on one Windows PC (3 × 30 seconds). Timings include default noise suppression, echo cancellation, encoding, decoding and buffering. They exclude network and device latency.

**Network tests** — We simulated four people talking at once with noise suppression and echo cancellation off. In both tests below, at least 95% of decoded voice frames took **under 0.1 seconds** from the end of capture to mixing at the receiving end, including network delay and excluding device latency.

| Test | Result |
| --- | --- |
| **20% random packet loss**, 6 Mbps each way per person, 35 ms one-way delay (3 × 10 min) | After error correction, each listener missed **fewer than 3 in 1,000** voice frames on average from any speaker. |
| **Sharing a file during the call**, 1.5–6 Mbps upload speeds (9 runs) | Three teammates downloaded the same 2 MiB file together. They handled **55%** of the file upload traffic, leaving **3.1 MiB** for the sender (medians). |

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
