[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · 日本語 · [한국어](README.ko.md)

<p align="center">
  <img src="assets/brand/appicon.png" alt="Bork" width="240">
</p>

Bork はゲーム向けの軽量で低遅延な P2P ボイスチャットアプリです。招待リンクから参加するか、スマートフォンの Bork でルームの QR コードを読み取って参加できます。アカウントは不要です。同じ LAN 内ならインターネット接続なしで通話できます。

[ルームチャットと個別チャット](openspec/specs/room-chat/spec.md)では、テキスト、画像、ファイルを送信できます。新しく参加したメンバーは、参加中のメンバーからルームの最近のメッセージを同期できます。個別チャットはそのときの参加者 2 人だけのものです。退出後に再参加すると新しい ID が発行されます。履歴はメモリ上にだけ保持されるため、全員が退出すると復元できません。

[ファイル](openspec/specs/file-transfer/spec.md)のダウンロードは受信者が保存先を確認すると始まります。ルームでは、最大 3 人のメンバーから同じファイルの異なる部分を同時に受信できます。ルームにいる間、Bork は他のメンバーの要求に応じて、ルームで送受信したファイルを端末の上り回線を使って自動配信します。ダウンロード中でも、検証と書き込みが済んだ部分から配信できます。リソースを解放するため、誰もダウンロードしていないファイルの配信を停止することがあります。個別チャットのファイルは送受信者の間だけで転送されます。

Bork は音声の送信を優先し、低遅延で安定したクリアな通話を目指します。ゲームに必要なリソースを確保できるよう、CPU、GPU、メモリの使用量を抑えます。

## 4 人通話の測定結果

**音声処理**　録音開始から再生準備までの時間は中央値で約 **52 ms**、波形を照合できた区間の 95% が **57 ms 以内**でした。Windows PC 1 台で 4 人分の合成音声を使って測定しました（30 秒間 × 3 回）。既定のノイズ抑制、エコーキャンセル、符号化・復号、バッファリングを含み、ネットワークと機器の遅延は除いています。

**ネットワーク試験**　下表ではノイズ抑制とエコーキャンセルを無効にし、4 人が同時に話す状況を再現しました。どちらも、収録完了から相手側のミキシングまでの時間は有効な音声フレームの 95% 以上で **0.1 秒未満**でした。模擬ネットワークの遅延を含み、機器の遅延は除いています。

| テスト条件 | 測定結果 |
| --- | --- |
| **ランダムなパケット損失 20%**、1 人あたり上り・下り各 6 Mbps、片道 35 ms（10 分間 × 3 回） | 誤り訂正後、どの経路でも音声フレームの欠落は 1,000 個あたり平均 **3 個未満**でした。 |
| **通話中のファイル共有**、上りは 1.5～6 Mbps の間で変動（9 回） | 3 人が同じ 2 MiB のファイルを同時にダウンロード。送信者のアップロード量は **3.1 MiB** で、ファイルのアップロード総量の **55%** を受信者が分担しました（いずれも中央値）。 |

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
