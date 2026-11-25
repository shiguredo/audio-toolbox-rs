# Decoder::callback が要求 0 パケットでもデータを設定する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/fix-decoder-zero-packet-request
- Polished: {YYYY-MM-DD}

## 目的

`Decoder::callback` は `*io_number_data_packets = requested_packets.min(1)` を設定する。
`requested_packets == 0` の場合、0 パケットを提供したことになるが、その直後に
`mData` / `mDataByteSize` / パケット記述を設定し、
`packet_provided_in_this_fill` を true にする。`decode_impl` は Fill の後に
`encoded_buf` をクリアするため、変換器が 0 パケットを要求すると入力が失われる
可能性がある。要求 0 のときはデータを設定せず、提供済みフラグも立てない。

## 現状

`src/lib.rs` の `Decoder::callback` は `requested_packets` を読み、
`*io_number_data_packets = requested_packets.min(1)` を設定する。その後に
`io_data.mBuffers[0].mData`、`mDataByteSize`、`packet_desc` を設定し、
`packet_provided_in_this_fill = true` とする。

`requested_packets == 0` の場合、0 パケットなのにデータを指し、提供済みフラグが
立つ。実測では `requested_packets` は 5 → 4 で、0 は観測されなかった。
AudioConverter の入力コールバックは通常 1 以上を要求する。0 パケット要求は
ヘッダーの契約上も通常の経路ではないが、防御的に扱う。

## 設計方針

`requested_packets == 0` のときは `*io_number_data_packets = 0` を設定し、
`io_data` とパケット記述を変更せず、`packet_provided_in_this_fill` も変更せずに
`noErr` を返す。AudioConverter の挙動を確認できないため、`noErr` と 0 パケット
（入力なし）とする。

要求 1 以上のときの動作は変更しない。

## 完了条件

- `requested_packets == 0` のとき、データを設定せず、提供済みフラグを立てない。
- 要求 1 以上のときの動作が変わらない。
- `Request 0` のケースを直接呼ぶ単体テストが追加される。
- 既存の `cargo test` / `cargo clippy` / `cargo fmt` が通る。
- `CHANGES.md` の develop に [FIX] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

`Decoder::callback` の `requested_packets` を読んだ直後、`provided` フラグと
`encoded_buf` の判定の前に、次のガードを追加する。

```rust
if requested_packets == 0 {
    *io_number_data_packets = 0;
    return sys::noErr as i32;
}
```

テストは private な `Decoder::callback` を `src/lib.rs` の `#[cfg(test)]` モジュールから
直接呼び、`requested_packets = 0` で `mData` が変更されず、
`packet_provided_in_this_fill` が false のままであることを確認する。
`Decoder` の `converter` が null のまま `Drop` されると
`AudioConverterDispose(null)` が呼ばれるため、`ManuallyDrop` を使うなどして
テスト側で回避する。

0 パケット要求が実際に起きるかは不明なため、再現できない場合はコードレビューで
確認する。モックやスタブは使わない。

`CHANGES.md` の追記例:
「`Decoder` のコールバックが 0 パケットを要求された場合に、入力パケットを
提供済みとして扱わないようにする」
