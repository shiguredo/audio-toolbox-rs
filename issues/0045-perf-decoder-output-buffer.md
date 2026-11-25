# Decoder::next_frame の出力バッファ確保を再利用する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/refactor-decoder-output-buffer
- Polished: {YYYY-MM-DD}

## 目的

`Decoder::decode_impl` は `next_frame` の呼び出しごとに
`vec![0i16; DECODE_BUF_FRAMES * OUTPUT_CHANNELS]` を確保し、23,040 バイトをゼロ初期化
する。1 パケットにつき「データあり」と「None」の 2 回呼ばれるため、AAC の 4,096
バイトの出力に対して 46,080 バイトの確保・解放が発生する。48 kHz ステレオで
約 2.16 MB/s、1 時間で約 7.8 GB のアロケーションになり、不要なゼロ初期化と解放を
削減する。

## 現状

`src/lib.rs` の `Decoder::decode_impl` は次のバッファを毎回確保する。

```rust
let mut pcm_buf = vec![0i16; DECODE_BUF_FRAMES * OUTPUT_CHANNELS];
```

`pcm_buf` は `truncate(size)` されて `Vec<i16>` として呼び出し側へ返る。呼び出し側が
drop するため、毎回の確保・解放になる。

計測（macOS 26.6.2、AAC-LC、48 kHz ステレオ、グローバルアロケーターで計測）:
- 1 パケットあたり 2 回、46,080 バイト。
- `next_frame` が `None` を返す呼び出しでも 23,040 バイトを確保する。
- 2 秒の音声のデコードは約 1 ms（約 1,700 倍リアルタイム）で、絶対的な
  ボトルネックではない。

## 設計方針

`Decoder` にフル長の `pcm_buf: Vec<i16>` フィールドを追加し、`decode_impl` では
長さを変えずに `pcm_buf.as_mut_ptr()` を Fill に渡す。出力は
`pcm_buf[..size].to_vec()` で使用分だけコピーして返す。ゼロ初期化は `Decoder` の
生成時の 1 回だけになり、23,040 バイトのゼロ初期化と 4,096 バイトの書き込みが、
4,096 バイトのコピーになる。

あるいは `decode_into(&mut [i16])` を追加し、呼び出し側がバッファを再利用できる
ようにする。公開 API の互換性を維持するため、既存の `next_frame` は残す。

コーデック別にバッファ長を変える案（AAC 1024、MP3 1152、Opus 5760 フレーム）も
検討する。出力容量を小さくしても、変換器は残りを内部にバッファするため安全性は
変わらない。

## 完了条件

- `next_frame` の呼び出しごとの 23,040 バイトの新規確保がなくなる
  （再利用バッファ方式の場合）。
- 出力 PCM の内容と長さが既存のテストと一致する。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。`decode_into` を
  追加する場合は [ADD] とする。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

`Decoder` に `pcm_buf: Vec<i16>` を追加し、`decode_impl` で再利用する。

1. `Decoder::new` で `pcm_buf: vec![0i16; DECODE_BUF_FRAMES * OUTPUT_CHANNELS]` を
   初期化する。
2. `decode_impl` では `pcm_buf` の長さを変えず、`pcm_buf.as_mut_ptr()` と
   `pcm_buf.len() * size_of::<i16>()` を Fill に渡す。
3. Fill の後に `pcm_buf[..size].to_vec()` を返す。`pcm_buf` 自体は切り詰めない。
4. 既存の `decode_impl` の `mDataByteSize` 検査とアラインメント検査は維持する。

テストは既存の `decode_then_loop_next_frame_consumes_all_output` などを通し、
複数パケットを連続してデコードしたときの出力長と内容が変わらないことを確認する。
必要なら criterion のベンチマークを追加するが、リポジトリに `benches/` がないため、
追加する場合は dev-dependencies の追加も含めて検討する。

`CHANGES.md` の追記例:
「`Decoder::next_frame` の出力バッファを再利用し、パケットごとの 23 KB の
アロケーションを削減する」
