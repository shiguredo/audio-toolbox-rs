# create_probe_converter がエラー status + 非 null の converter を dispose しない

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/fix-probe-converter-error-leak
- Polished: {YYYY-MM-DD}

## 目的

`codec_info::create_probe_converter` は `AudioConverterNew` の戻り値が非ゼロ status
でも converter が非 null の場合、`None` を返して converter を解放しない。
`supported_codecs()` はこの関数をコーデックごとに呼ぶため、エラー時にリークする
可能性がある。防御的に、非 null の converter は必ず dispose する。

## 現状

`src/codec_info.rs` の `create_probe_converter` は次の判定をしている。

```rust
if status != 0 || converter.is_null() {
    return None;
}
```

`AudioConverterNew` がエラー時に非 null を返す保証はないが、契約上は converter を
dispose する責任が呼び出し側にある。`query_bitrate_control_modes` は `Some(converter)`
のときだけ dispose する。

`supported_codecs()` を 2 万回呼び出した計測では RSS の増加は 115 KB 程度で、
明確なリークは観測されていない。この経路が実際に踏まれたかは不明である。

## 設計方針

`converter.is_null()` を先に検査し、非 null かつ status 非ゼロなら
`AudioConverterDispose(converter)` してから `None` を返す。成功時は現行どおり
`Some(converter)` を返す。

エラー status + 非 null を再現するテストは、`AudioConverterNew` の実装依存で
難しい。モックやスタブは使わず、コードレビューと既存テストで確認する。

## 完了条件

- `create_probe_converter` が非 null の converter をすべて dispose する。
- 既存の `supported_codecs` のテストが通る。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop に [FIX] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

```rust
if converter.is_null() {
    return None;
}
if status != 0 {
    unsafe {
        sys::AudioConverterDispose(converter);
    }
    return None;
}
Some(converter)
```

`query_bitrate_control_modes` の dispose は現行のまま維持する。
`CHANGES.md` の追記例:
「コーデック照会用の AudioConverter 生成がエラー status と非 null の converter を
返した場合に、converter を dispose するようにする」
