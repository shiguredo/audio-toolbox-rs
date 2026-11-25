# Encoder::encode_impl が K_NO_MORE_INPUT 時の部分出力を捨てる

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/fix-encoder-partial-output-no-more-input
- Polished: {YYYY-MM-DD}

## 目的

`AudioConverterFillComplexBuffer` は、入力コールバックがエラー（`K_NO_MORE_INPUT` を
含む）を返した場合でも、既に生成した出力を `mDataByteSize` に書いて返す契約である。
`Encoder::encode_impl` は `status == K_NO_MORE_INPUT` のとき `mDataByteSize` を
読まずに `None` を返すため、出力が生成されていれば失われる。デコーダー側は同じ
状況を明示的に処理しており、エンコーダー側も揃える。

## 現状

`src/lib.rs` の `Encoder::encode_impl` は次の順に処理する。

```rust
let status = unsafe {
    sys::AudioConverterFillComplexBuffer(...)
};
if status == K_NO_MORE_INPUT {
    return Ok(None);
}
Error::check(status, "AudioConverterFillComplexBuffer")?;

let size = output_buffer_list.mBuffers[0].mDataByteSize as usize;
```

`K_NO_MORE_INPUT` の場合は `size` を読まずに `None` を返す。
`Decoder::decode_impl` は `K_NO_MORE_INPUT` を成功扱いし、`mDataByteSize` を読んで
部分出力を返す。

実測（macOS 26.6.2、AAC-LC、48 kHz ステレオ）では、エンコーダーの
`K_NO_MORE_INPUT` は常に `mDataByteSize == 0` で、現状のデータ損失は確認されて
いない。`io_packets = 1` なので、出力を 1 パケット生成した後に同じ Fill 内で
追加入力を要求する状況が起きにくい。

issue 0016 は「非 `K_NO_MORE_INPUT` エラー時の drain 済み PCM の行方」を扱っており、
本 issue の `K_NO_MORE_INPUT` 時の部分出力は対象外と明記されている。

## 設計方針

`K_NO_MORE_INPUT` のときも `size` を読み、`size > 0` なら `EncodedFrame` を返す。
`size == 0` なら `None` を返す。`size > ENCODE_BUF_SIZE` の検査は現行どおり行う。

`samples` の計算は `old_samples - new_samples` のままとする。`K_NO_MORE_INPUT` の
ときに出力を返すと、呼び出し側の `encode` ループは継続するが、次の Fill で再度
`K_NO_MORE_INPUT` になる可能性がある。`size > 0` のときだけ返すことで、出力が
ない場合の無限ループを避ける。

## 完了条件

- `encode_impl` が `K_NO_MORE_INPUT` かつ `size > 0` の場合にフレームを返す。
- `K_NO_MORE_INPUT` かつ `size == 0` の場合は `None` を返す。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop に [FIX] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

`status` の検査を `K_NO_MORE_INPUT` とその他で分け、`size` の共通処理へ合流させる。

```rust
if status == K_NO_MORE_INPUT {
    let size = output_buffer_list.mBuffers[0].mDataByteSize as usize;
    if size == 0 {
        return Ok(None);
    }
    // size の検査と EncodedFrame の生成へ合流する
}
```

実際の変換器で `K_NO_MORE_INPUT` と部分出力の同時発生を再現するのは難しいため、
再現できない場合はコードレビューで確認し、その旨を PR に記録する。モックや
スタブは使わない。

`CHANGES.md` の追記例:
「`AudioConverterFillComplexBuffer` が `K_NO_MORE_INPUT` と同時に返した部分出力を
破棄しないようにする」
