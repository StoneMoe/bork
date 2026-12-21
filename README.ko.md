[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · 한국어

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork는 게임을 위한 가벼운 저지연 P2P 음성 채팅 앱입니다. 초대 링크로 방에 참여하거나 스마트폰의 Bork에서 방의 QR 코드를 스캔해 참여할 수 있습니다. 계정이 필요 없으며 같은 LAN에서는 인터넷 연결 없이도 통화할 수 있습니다.

Bork는 음성 전송을 우선하며 지연이 짧고 안정적이며 선명한 통화를 목표로 합니다. 게임에 필요한 자원을 확보할 수 있도록 CPU, GPU, 메모리 사용량을 줄입니다.

## 아키텍처

- [bork-core](crates/bork-core/)는 초대, 방 상태, [세션 프로토콜](openspec/specs/session-protocol/spec.md)을 처리합니다. 호스트는 시계와 I/O를 제공합니다.
- [bork-engine](crates/bork-engine/)은 네트워크, 장치, 파일을 관리합니다. [bork-media](crates/bork-media/)는 Opus 인코딩과 디코딩, 오디오 처리, 믹싱을 담당합니다.
- [데스크톱 앱](crates/bork-desktop/)은 Windows, macOS, Linux에서 egui와 wgpu를 사용합니다.
- [Android와 iOS 앱](mobile/)은 Kotlin Multiplatform으로 앱 모델을 공유하고 [UniFFI](crates/bork-ffi/)를 통해 같은 Rust 엔진을 호출합니다. Android UI에는 Compose와 Material 3를, iOS UI에는 SwiftUI와 UIKit을 사용합니다.
- 선택 사항인 [트래커](tracker/)는 피어가 서로를 찾도록 돕습니다. 음성이나 영상은 중계하지 않습니다.

## 개발

데스크톱 빌드에는 Rust 안정 버전(Edition 2024), CMake, C/C++ 도구 모음, 대상 플랫폼 SDK가 필요합니다. [CI](.github/workflows/build-release.yml)에서는 Rust 1.98.1을 사용합니다.

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[모바일 앱 빌드](AGENTS.md#移动端)에는 `make android`와 `make ios`를 사용합니다.

[개발 가이드](AGENTS.md#开发) · [명세](openspec/specs/) · [릴리스 절차](scripts/release/README.md)
