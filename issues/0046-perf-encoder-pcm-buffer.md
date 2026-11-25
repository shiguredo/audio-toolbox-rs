# Encoder::encode の一括入力で Vec::drain が O(N²) になり、容量も保持する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/refactor-encoder-pcm-buffer
- Polished: {YYYY-MM-DD}

## 目的

`Encoder::encode` は受け取った PCM を一度 `pcm_buf` へコピーし、コールバックが
1 パケット提供するたびに `pcm_buf.drain(0..drain_end)` で先頭を取り除く。
`Vec::drain` は残りを前へ詰めるため、入力長 N に対して O(N²) の移動が発生する。
また、`drain` は容量を解放しないため、一度大きな入力を渡すと `Encoder` の寿命まで
メモリを保持する。1024 フレームずつ渡す使い方では問題にならないが、ファイル全体を
一括で渡す使い方では速度とメモリの両方が悪化する。

## 現状

`src/lib.rs` の `Encoder::encode` は `self.pcm_buf.extend_from_slice(pcm)` で入力を
全部コピーする。`Encoder::callback` は `this.pcm_buf.drain(0..drain_end)` で提供分を
取り除く。`Vec::drain` は削除後の要素を前へ移動し、容量は保持する。

実測（macOS 26.6.2、48 kHz ステレオ、無音 PCM、release ビルド）:

| 入力長 | パケット数 | 所要時間 |
| --- | --- | --- |
| 10 秒 | 471 | 0.037 秒 |
| 60 秒 | 2,815 | 0.311 秒 |
| 120 秒 | 5,628 | 1.066 秒 |
| 300 秒 | 14,065 | 6.263 秒 |
| 600 秒 | 28,128 | 26.045 秒 |

入力長を 2 倍にすると所要時間が約 3.4〜4.2 倍になり、二次で増えている。
60 秒（11,250 KiB）の一括入力を渡すと、ドレイン後の RSS が約 12,750 KiB 高い
ままになる。

`examples/sine_to_mp4.rs` は 1024 フレームずつ渡すため、この問題は起きない。

## 設計方針

`pcm_buf` の先頭を毎回詰めるのをやめ、読み出し位置 `pcm_pos` を持って
`&pcm_buf[pcm_pos..]` をコールバックに渡す。`encode` で末尾に追加するとき、
`pcm_pos` が大きくなったら定期的に `pcm_buf.drain(..pcm_pos)` で詰める、または
`VecDeque` を使う。

`samples` の会計は `pcm_buf.len() / channels` ではなく、読み出し可能なフレーム数
`(pcm_buf.len() - pcm_pos) / channels` を使う。`finish` 後の読み出し位置の扱いも
整理する。

`pcm_buf` が空になったら `shrink_to_fit()` する、または一括入力を 1 パケット分ずつ
コピーする。既存の `encode` / `finish` / `next_frame` の API と出力は変えない。

## 完了条件

- 一括入力のエンコード時間が入力長に対して二次で増えない（10 / 60 / 120 / 300 秒の
  測定で確認する）。
- ドレイン後の RSS が入力長に比例して残らない（必要なウィンドウだけ保持する）。
- 1024 フレームずつ渡した場合と一括で渡した場合で、出力パケット列と `samples` の
  総和が一致する回帰テストが追加される。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

1. `Encoder` に `pcm_pos: usize` を追加する（または `VecDeque` に置き換える）。
2. `Encoder::callback` のコピー元を `this.pcm_buf[this.pcm_pos..this.pcm_pos + num_samples]`
   に変更し、`drain_end` の代わりに `pcm_pos += packets * channels` とする。
3. `encode_impl` の `old_samples` / `new_samples` を読み出し可能フレーム数で計算する。
4. `pcm_pos` が一定量を超えたら `pcm_buf.drain(..pcm_pos)` で詰め、`pcm_pos = 0` に戻す。
5. `pcm_buf` が空になったら `shrink_to_fit()` を呼ぶ。
6. 一括入力とチャンク入力の出力一致テストを追加する。

`CHANGES.md` の追記例:
「`Encoder::encode` に大きな PCM を一括で渡したときの O(N²) のバッファ移動と、
ドレイン後の容量保持を解消する」
