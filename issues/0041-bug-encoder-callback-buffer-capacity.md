# Encoder::callback が変換器バッファの容量 mDataByteSize を検査しない

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/fix-encoder-callback-buffer-capacity
- Polished: {YYYY-MM-DD}

## 目的

`AudioConverterComplexInputDataProc` の契約では、変換器が渡す `AudioBufferList` は
`mDataByteSize == 0` または `mData == NULL` のとき空であり、コールバックが自前の
バッファを提供しなければならない。現実装は `mData == NULL` だけを検査し、
`mDataByteSize` を無視して書き込むため、容量が不足するバッファが渡されると
ヒープ外書き込みになる。変換器の実装差分や将来の macOS で壊れないよう、
入口の容量を検査する。

## 現状

`src/lib.rs` の `Encoder::callback` は、`io_data.mBuffers[0].mData` が null のときは
`scratch_buf` にコピーし、非 null のときは
`std::slice::from_raw_parts_mut(io_data.mBuffers[0].mData.cast(), num_samples)` で
コピーする。`io_data.mBuffers[0].mDataByteSize` は入口では容量を表すが、
この値を一切見ていない。

AudioConverter.h の `AudioConverterComplexInputDataProc` には次の記述がある。

> The buffer list may also be empty (mDataByteSize == 0 and/or mData == NULL),
> in which case the callback must provide its own buffers.

そのため、`mData` が非 null でも `mDataByteSize` が 0、または書き込む `size` 未満で
ある場合は、変換器のバッファへ書き込んではならない。現実装は非 null なら
必ずコピー分岐に入る。

2026-11-25 の macOS 26.6.2 では、変換器は `requested * channels * 2` バイト
（1024 パケット、2ch で 4096 バイト）のバッファを渡すことを確認している。
現行 OS では容量不足は再現しないが、契約上は容量 0 の非 null バッファが
許される。

## 設計方針

コピー前に `capacity = io_data.mBuffers[0].mDataByteSize as usize` を取得し、
`mData` が null または `capacity < size` のとき `scratch_buf` 経路へ切り替える。
`scratch_buf` は `clear` と `extend_from_slice` で必要量を確保する。
変換器のバッファを使う場合は、コピー後に `mDataByteSize = size` を設定する
現行の動作を維持する。

## 完了条件

- `Encoder::callback` が `mDataByteSize` を検査し、容量が `size` 未満のときは
  変換器のバッファへ書き込まない。
- `mData` が非 null で `mDataByteSize = 0` のケース、および `mDataByteSize` が
  `size - 1`（`size` が 2 以上の場合）のケースで、`scratch_buf` 経路が使われ、
  PCM が正しくコピーされる単体テストが追加される。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop に [FIX] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

`Encoder::callback` のコピー分岐を次の条件に変更する。

```rust
let capacity = io_data.mBuffers[0].mDataByteSize as usize;
if io_data.mBuffers[0].mData.is_null() || capacity < size as usize {
    // scratch_buf にコピー
} else {
    // 変換器のバッファにコピー
}
```

テストは private な `Encoder::callback` を `src/lib.rs` の `#[cfg(test)]` モジュールから
直接呼ぶ。`Encoder` の `converter` が null のまま `Drop` されると
`AudioConverterDispose(null)` が呼ばれるため、`ManuallyDrop` を使うなどして
テスト側で回避する。`AudioBufferList` の `mData` を非 null、`mDataByteSize` を 0 に
したケースと、`size - 1` にしたケースを用意する。

`CHANGES.md` の追記例:
「変換器が用意した入力バッファの容量を検査し、容量不足時は自前バッファを
使うようにする」
