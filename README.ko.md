[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · 한국어

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork는 게임을 위한 가벼운 저지연 P2P 음성 채팅 앱입니다. 초대 링크로 방에 참여하거나 스마트폰의 Bork에서 방의 QR 코드를 스캔해 참여할 수 있습니다. 계정이 필요 없으며 같은 LAN에서는 인터넷 연결 없이도 통화할 수 있습니다.

[방 채팅과 일대일 채팅](openspec/specs/room-chat/spec.md)에서 글과 사진, 파일을 보낼 수 있습니다. 새로 참여한 사람은 방에 있는 다른 참여자로부터 최근 방 메시지를 동기화할 수 있습니다. 일대일 채팅은 현재 참여 중인 두 사람에게만 표시됩니다. 방을 나갔다가 다시 들어오면 새 ID가 발급됩니다. 채팅 기록은 메모리에만 보관되므로 모두 나가면 복구할 수 없습니다.

[파일](openspec/specs/file-transfer/spec.md)은 받는 사람이 저장 위치를 확인해야 다운로드가 시작됩니다. 방에서는 최대 3명에게서 같은 파일의 서로 다른 부분을 동시에 받을 수 있습니다. 방에 있는 동안 다른 참여자가 요청하면 Bork는 방 채팅에서 주고받은 파일을 자동으로 업로드합니다. 이때 기기의 업로드 대역폭을 사용합니다. 다운로드 중에도 검증을 마치고 디스크에 기록한 부분은 업로드할 수 있습니다. 자원을 확보하기 위해 현재 아무도 다운로드하지 않는 파일의 공유를 중단할 수 있습니다. 일대일 채팅의 파일은 두 사람 사이에서만 전송됩니다.

Bork는 음성 전송을 우선하며 지연이 짧고 안정적이며 선명한 통화를 목표로 합니다. 게임에 필요한 자원을 확보할 수 있도록 CPU, GPU, 메모리 사용량을 줄입니다.

## 4인 통화 측정 결과

**음성 처리** — 녹음 시작부터 재생 준비까지 걸린 시간의 중앙값은 약 **52 ms**였고, 파형이 일치한 구간의 95%는 **57 ms 이내**였습니다. Windows PC 한 대에서 4명의 합성 음성으로 30초씩 3회 측정했습니다. 기본 소음 억제, 에코 제거, 인코딩, 디코딩, 버퍼링을 포함하고 네트워크와 장치 지연은 제외했습니다.

**네트워크 테스트** — 아래에서는 소음 억제와 에코 제거를 끄고 4명이 동시에 말하는 상황을 재현했습니다. 두 실험 모두 녹음 완료부터 상대방의 오디오 믹싱까지 유효한 음성 프레임의 95% 이상이 **0.1초 미만** 걸렸습니다. 모의 네트워크 지연은 포함하고 장치 지연은 제외했습니다.

| 테스트 조건 | 측정 결과 |
| --- | --- |
| **무작위 패킷 손실 20%**, 1인당 업로드와 다운로드 각각 6 Mbps, 편도 35 ms (10분씩 3회) | 오류 정정 후 모든 경로에서 음성 프레임 1,000개당 누락된 프레임은 평균 **3개 미만**이었습니다. |
| **통화 중 파일 공유**, 업로드 속도 1.5~6 Mbps로 변동 (9회) | 팀원 3명이 같은 2 MiB 파일을 동시에 다운로드했습니다. 팀원들이 분담한 파일 업로드 비율은 **55%**, 보낸 사람의 업로드 용량은 **3.1 MiB**였습니다(각각 중앙값). |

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
