# Encoder::finish 後の encode が入力を黙って捨てる

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/fix-encoder-encode-after-finish
- Polished: {YYYY-MM-DD}

## 目的

`Encoder::finish` は変換器へ EOS を通知する。その後に `encode` を呼ぶと `Ok(())` が
返るが、変換器は追加入力からフレームを生成しないため、入力がサイレントに失われる。
呼び出し側が終端後の誤用に気づけるよう、`encode` は `Err` を返す。

## 現状

`src/lib.rs` の `Encoder::finish` は `self.eos = true` にして `encode_impl` を回す。
`Encoder::encode` は `eos` を検査せず、`pcm_buf` へ追加して `encode_impl` を回す。
`Encoder::callback` は `eos` が真だと端数でもデータを提供する。

実測では、1024 フレームの正弦波を `finish` 後に `encode` すると `Ok(())` が返り、
`next_frame` の `samples` は 0、パケットも 0 だった（macOS 26.6.2、48 kHz ステレオ、
AAC-LC）。変換器が EOS 後に追加入力を受け付けるかは Apple のドキュメントに
明記されておらず、実測でも受け付けなかった。

## 設計方針

`Encoder::encode` の先頭で `self.eos` を検査し、真なら `kAudio_ParamError` の
`Error` を返す。`function` は既存の命名に合わせて
`"Encoder::encode(finished)"` などとする。

`finish` は冪等のまま（複数回呼んでも `Ok(())`）とする。`finish` 後の `encode` を
例外的に許可する仕様は採用しない。変換器の状態を戻す方法がないためである。

非 `K_NO_MORE_INPUT` エラー時の drain 済み PCM の契約は issue 0016 の対象であり、
本 issue では扱わない。

## 完了条件

- `finish` 後の `encode` が `Err` を返し、`pcm_buf` を変更しない。
- `finish` 後の `encode` の回帰テストが追加される。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop に [FIX] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

`Encoder::encode` の冒頭にガードを追加する。

```rust
if self.eos {
    return Err(Error {
        status: sys::kAudio_ParamError,
        function: "Encoder::encode(finished)",
    });
}
```

テストは `Encoder::new` → `encode` → `finish` → `encode` の順に呼び、2 回目の
`encode` が `Err` を返し、`next_frame` が `None` のままであることを確認する。
既存の `encode_silent` などのテストが引き続き通ることも確認する。

`CHANGES.md` の追記例:
「`Encoder::finish` 後に `encode` を呼んだ場合にエラーを返すようにする」
