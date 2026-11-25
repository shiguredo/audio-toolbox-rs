# EncodedFrame::samples のフラッシュ時の意味を明記する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/update-encoded-frame-flush-docs
- Polished: {YYYY-MM-DD}

## 目的

AAC-LC エンコーダーは `finish` 時に、入力サンプルを消費せずにフラッシュパケットを
返すことがある。このとき `EncodedFrame::samples` は 0 になるが、現在の rustdoc は
「このフレームに含まれている PCM サンプル数（チャンネルあたり）」「AAC-LC の場合は
通常 1024」と読めるため、利用者が 0 を異常値と誤解したり、MP4 のサンプル duration に
そのまま使ったりする。`samples` の意味を「入力として消費したサンプル数」と明記し、
フラッシュ時は 0 になること、デコード後のフレーム数とは別であることを示す。

## 現状

`src/lib.rs` の `EncodedFrame::samples` の rustdoc は「このフレームに含まれている
PCM サンプル数（チャンネルあたり）」「AAC-LC の場合は通常 1024」としている。

実測（macOS 26.6.2、48 kHz ステレオ、AAC-LC、128 kbps）:
- 2 秒の正弦波で 96 パケット中 2 パケットが `samples == 0`。
- 4,096 フレームの入力で 7 パケット中 3 パケットが `samples == 0`。
- `finish` 後のフラッシュパケットは `samples == 0` だが、デコードすると 1024 フレームを
  返す。

同梱の `examples/sine_to_mp4.rs` は `samples` を使わず、すべてのサンプルを
1024 フレームとして mux している。この example の扱いは別 issue で検討する。

## 設計方針

コードの挙動は変更せず、rustdoc と `skills/shiguredo-audio-toolbox/SKILL.md` を
実態に合わせる。

- `EncodedFrame::samples` は「このエンコードで入力から消費した PCM サンプル数
  （チャンネルあたり）。`finish` 後のフラッシュパケットでは 0 になる。デコード後の
  フレーム数ではない」と明記する。
- `Encoder::finish` の rustdoc に「入力サンプルを消費しないフラッシュパケットが
  返ることがある」と追記する。
- デコード後のフレーム数はコーデックのパケット長で決まり、AAC-LC は 1024 フレームで
  あることを併記する。

## 完了条件

- `EncodedFrame::samples` と `Encoder::finish` の rustdoc が実態に合っている。
- `skills/shiguredo-audio-toolbox/SKILL.md` にフラッシュ時の `samples == 0` と
  デコード後フレーム数の違いが記載される。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

rustdoc と `SKILL.md` を次の内容で修正する。

- `samples`: 「このエンコードで入力から消費した PCM サンプル数（チャンネルあたり）。
  `finish` 後のフラッシュパケットでは 0 になる。デコード後のフレーム数ではない。」
- `finish`: 「入力サンプルを消費しないフラッシュパケットが返ることがある。
  `EncodedFrame::samples` は 0 になるが、デコードするとコーデックのパケット長
  （AAC-LC は 1024 フレーム）を返す。」

`CHANGES.md` の追記例:
「`EncodedFrame::samples` のフラッシュ時の意味と、デコード後フレーム数との違いを
rustdoc に明記する」
