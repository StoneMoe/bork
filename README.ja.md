[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · 日本語 · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork はゲーム向けの軽量で低遅延な P2P ボイスチャットアプリです。招待リンクから参加するか、スマートフォンの Bork でルームの QR コードを読み取って参加できます。アカウントは不要です。同じ LAN 内ならインターネット接続なしで通話できます。

Bork は音声の送信を優先し、低遅延で安定したクリアな通話を目指します。ゲームに必要なリソースを確保できるよう、CPU、GPU、メモリの使用量を抑えます。

## アーキテクチャ

- [bork-core](crates/bork-core/) は招待、ルームの状態、[セッションプロトコル](openspec/specs/session-protocol/spec.md)を扱います。時刻と I/O はホスト側が提供します。
- [bork-engine](crates/bork-engine/) はネットワーク、デバイス、ファイルを管理します。[bork-media](crates/bork-media/) は Opus のエンコードとデコード、音声処理、ミキシングを担当します。
- [デスクトップ版](crates/bork-desktop/)は Windows、macOS、Linux で egui と wgpu を使います。
- [Android 版と iOS 版](mobile/)は Kotlin Multiplatform でアプリのモデルを共有し、[UniFFI](crates/bork-ffi/) 経由で同じ Rust エンジンを呼び出します。UI には Android 版で Compose と Material 3、iOS 版で SwiftUI と UIKit を使います。
- 任意で利用できる [Tracker](tracker/) はピアの検出を支援します。音声や映像は中継しません。

## 開発

デスクトップ版のビルドには安定版 Rust（Edition 2024）、CMake、C/C++ ツールチェーン、対象プラットフォームの SDK が必要です。[CI](.github/workflows/build-release.yml) では Rust 1.98.1 を使います。

```sh
cargo run --locked -p bork-desktop
cargo test --locked --workspace
cargo build --locked --release -p bork-desktop
```

[モバイル版のビルド](AGENTS.md#移动端)には `make android` と `make ios` を使います。

[開発ガイド](AGENTS.md#开发) · [仕様](openspec/specs/) · [リリース手順](scripts/release/README.md)
