# Decoder::finish の契約を実態に合わせる

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/update-decoder-finish-contract
- Polished: {YYYY-MM-DD}

## 目的

`Decoder::finish` の rustdoc は「デコーダーに、これ以上データが来ないことを伝える」と
読めるが、実装は変換器へ EOS を通知せず、`eos` フラグで「入力がないときの Fill を
省略する」だけである。実際には `finish` 後も `decode` が受理され、パケットを
デコードできる。契約と実装の乖離をなくし、呼び出し側が `finish` を終端と誤解しない
ようにする。

## 現状

`src/lib.rs` の `Decoder::finish` は `self.eos = true` にするだけである。
`Decoder::decode_impl` は `eos && encoded_buf.is_empty()` のときだけ早期リターンする。
未処理パケットがある場合や、`finish` 後に `decode` した場合は Fill を実行し、
コールバックは `eos` に関係なくパケットを提供する。

実測では、`finish` の直後に空の `next_frame()` を呼んで `Ok(None)` を得た後でも、
7 パケットを連続して decode し、すべて 1024 フレームが返った（macOS 26.6.2、
AAC-LC、48 kHz ステレオ）。一方、`Encoder::finish` は実際に終端になるため、
Encoder と Decoder で非対称である。

## 設計方針

挙動は変更せず、rustdoc と `skills/shiguredo-audio-toolbox/SKILL.md` を実態に合わせる。

- `Decoder::finish` は「入力がこれ以上来ないことを示すマーカーであり、デコーダーを
  終端しない。`eos` を立て、入力が空のときの `next_frame` 呼び出しを省略する。
  変換器へ EOS を通知しないため、`finish` 後も `decode` は受理される」と明記する。
- 終端を強制する仕様変更（`finish` 後の `decode` を `Err` にする）は、既存利用者の
  `finish` の使い方を壊す可能性があるため、本 issue では採用しない。必要なら
  別 issue で検討する。
- `SKILL.md` の `finish` の説明も合わせる。

## 完了条件

- `Decoder::finish` の rustdoc と `SKILL.md` が実態に合っている。
- `finish` 後の `decode` が受理され、PCM が返ることを確認する回帰テストが追加される。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

rustdoc を次の内容に修正する。

> 入力がこれ以上来ないことを示すマーカー。`eos` を立て、入力が空のときの
> `next_frame` 呼び出しを省略する。変換器へ EOS を通知しないため、`finish` 後も
> `decode` は受理される。

テストは `Encoder` で生成した有効な AAC-LC パケットを使い、`Decoder::new` →
`finish` → `decode` → `next_frame` の順に呼び、PCM が返ることを確認する。既存の
`finish_after_empty_decode_does_not_error` と矛盾しないようにする。

`CHANGES.md` の追記例:
「`Decoder::finish` が終端ではなく、`finish` 後も `decode` を受理することを
rustdoc に明記する」
