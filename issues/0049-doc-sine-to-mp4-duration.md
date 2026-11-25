# sine_to_mp4 の MP4 が入力より 20 ms 長くなる理由と priming の扱いを明記する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/update-sine-to-mp4-duration-docs
- Polished: {YYYY-MM-DD}

## 目的

`examples/sine_to_mp4.rs` は、すべての `EncodedFrame` を
`duration: FRAMES_PER_PACKET`（1024）として mux する。AAC-LC エンコーダーは
`finish` 時に `samples == 0` のフラッシュパケットを返すため、MP4 の再生時間が
入力サンプル数より長くなる。実測では 1 秒の入力で 50 パケット（51,200 フレーム、
49,088 valid + 2,112 priming）となり、再生時間が 1.022667 秒（入力 1.002667 秒）
になる。5 秒でも同じく 20 ms 長い。example の出力の制約と priming の扱いを
README と example のコメントに明記し、利用者が再生時間の差を誤解しないようにする。

## 現状

`examples/sine_to_mp4.rs` の `Sample` は `duration: FRAMES_PER_PACKET` を固定的に
設定している。`EncodedFrame::samples` は使っていない。

エンコーダーは `finish` 後に `samples == 0` のフラッシュパケットを返す。AAC-LC の
デコード後のフレーム数は 1024 である。`afinfo` の結果は次のとおり。

| 入力 | パケット数 | 総フレーム数 | valid + priming | 再生時間 | 入力時間 |
| --- | --- | --- | --- | --- | --- |
| 1 秒 | 50 | 51,200 | 49,088 + 2,112 | 1.022667 秒 | 1.002667 秒 |
| 5 秒 | 238 | 243,712 | 241,600 + 2,112 | 5.033333 秒 | 5.013333 秒 |

どちらも +960 フレーム（20 ms）長い。3 つのフラッシュパケット（3,072 フレーム）から
priming の 2,112 フレームを引いた分である。入力は 1024 フレーム単位に切り上げられる
ため、その分も上乗せされる。

`shiguredo_mp4` の `Mp4FileMuxer` には edit list を設定する API がない。また、
`Encoder` は AAC の priming（2,112 フレーム）を公開していない。このため、example
だけで再生時間を入力に一致させる修正は、edit list のサポートまたは priming を
取得する API の追加が必要になる。

## 設計方針

本 issue では、example の出力の制約を docs に明記する。コードの挙動は変更しない。

- README または example のコメントに、次を書く。
  - すべてのサンプルを 1024 フレームとして mux している。
  - AAC-LC のフラッシュパケットと priming により、再生時間が入力より約 20 ms
    長くなる。
  - gapless にするには edit list で priming を飛ばす必要があるが、現在の
    `Mp4FileMuxer` は edit list を書けない。
- `EncodedFrame::samples` の意味は issue 0043 で明記する。本 issue では重複して
  書かない。
- コード修正（edit list の追加、priming API の追加）は、別 issue で扱う。本 issue に
  混在させない。

## 完了条件

- README または `examples/sine_to_mp4.rs` のコメントに、再生時間が入力より約 20 ms
  長くなる理由と priming の扱いが記載される。
- `afinfo` で確認した 1 秒 / 5 秒の数値が docs の説明と矛盾しない。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

README の「使い方」または example のセクションに、次の文言を追加する。

> `sine_to_mp4` はすべてのサンプルを 1024 フレームとして mux します。AAC-LC の
> フラッシュパケットと priming（2,112 フレーム）のため、出力の再生時間は入力より
> 約 20 ms 長くなります。gapless にするには edit list が必要ですが、現在の
> `shiguredo_mp4` の `Mp4FileMuxer` は edit list を書きません。

example のコメントにも同じ注意を 1 行入れる。

`CHANGES.md` の追記例:
「`sine_to_mp4` の出力が AAC のフラッシュパケットと priming で約 20 ms 長くなる
ことを README に明記する」
