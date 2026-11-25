# MP3 / Opus の実パケットデコードテストを追加する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/add-mp3-opus-decode-tests
- Polished: {YYYY-MM-DD}

## 目的

`tests/test_decoder.rs` は MP3 / Opus について `Decoder::new` の成功だけを確認し、
実際のパケットをデコードしていない。デコーダーの共有パス（パケット記述、
1 パケット提供、出力サイズ）は AAC-LC でしか回帰テストされておらず、MP3 / Opus
固有のフレーム数やパケット長の扱いが壊れても検出できない。実パケットを使った
回帰テストを追加する。

## 現状

`tests/test_decoder.rs` の `init_decoder_mp3` / `init_decoder_opus` は
`Decoder::new` の成功のみを確認する。

`Decoder::callback` は `out_data_packet_description` に 1 パケット分の記述を設定し、
`mDataByteSize` にパケット長を設定する。MP3 / Opus の可変長パケットでも同じ経路を
通る。

手元の調査では、ffmpeg で生成した MP3 85 フレーム（44.1 kHz、2 秒）で 97,391
フレーム、Opus 101 パケット（48 kHz、2 秒）で 96,840 フレームを、エラー 0 で
デコードできた。ただし、この計測は一時的なプログラムによるもので、リポジトリの
テストには含まれていない。テスト用の音声ファイルはリポジトリに存在しない。

## 設計方針

`tests/data/` に小さな MP3 / Opus のパケット列を追加し、`include_bytes!` または
`std::fs::read` で読み込んでデコードする。テスト時に外部コマンド（ffmpeg 等）で
生成せず、CI 環境に依存しないよう、リポジトリに固定の小さなフィクスチャを置く。

MP3 は 44.1 kHz ステレオ、Opus は 48 kHz ステレオで、`Decoder::decode` →
`next_frame` のループがエラーなく進み、フレーム数が 0 より大きいことを確認する。
1 パケットあたりのフレーム数がコーデックの上限（MP3 1152、Opus 5760）を超えない
ことも確認する。

可能なら、AAC-LC の既存テストと同じく、総フレーム数が入力パケット数 × フレーム数の
近傍であることを確認する。MP3 / Opus はエンコーダーのプライミングやコンテナの
プリスキップがあるため、許容範囲を広めにする。

## 完了条件

- MP3 / Opus の実パケットをデコードするテストが `tests/test_decoder.rs` に追加される。
- テストは外部コマンドなしで実行でき、`cargo test` が通る。
- テストのログメッセージは日本語、テスト名は英語とする。
- フィクスチャの生成方法とライセンスを `tests/data/README.md` に記録する。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

1. MP3 / Opus の小さなパケット列を生成し、`tests/data/` に置く。形式は
   長さプレフィックス付きのバイナリ、または 1 ファイル 1 パケットのディレクトリと
   する。テストコードが読みやすい形式を選ぶ。
2. `tests/data/README.md` に生成方法（使用したエンコーダー、ビットレート、
   サンプルレート、パケット数）とライセンスを記録する。
3. `tests/test_decoder.rs` に MP3 / Opus のデコードテストを追加する。
4. 既存の `init_decoder_mp3` / `init_decoder_opus` と重複しないようにする。
5. パケットごとのフレーム数上限と、総フレーム数の妥当性を確認する。

`CHANGES.md` の追記例:
「MP3 / Opus の実パケットを使ったデコードの回帰テストを追加する」
