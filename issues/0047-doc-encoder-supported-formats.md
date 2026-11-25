# エンコーダーの対応チャンネル数とサンプルレートを明記する

- Created: 2026-11-25
- Completed: {YYYY-MM-DD}
- Branch: feature/update-encoder-supported-formats-docs
- Polished: {YYYY-MM-DD}

## 目的

`EncoderConfig` は `channels: u8` と `sample_rate: u32` を受け付けるが、実際に
AudioConverter が受け付ける範囲は限られる。6ch 以上で `bitrate` を指定すると
`kAudioCodecUnsupportedFormatError`（`'!dat'`）になり、8 kHz / 96 kHz / 192 kHz は
`AudioConverterNew` で失敗する。3ch 以上はチャンネルレイアウトを設定していないため、
出力のチャンネル順序は Apple の既定に依存する。これらの制約を README / rustdoc /
`SKILL.md` に明記し、利用者が実行時エラーで初めて気づく状態を避ける。

## 現状

`EncoderConfig::channels` は 1〜255 を受け付ける。`Encoder::new` は 0 だけを拒否する。
`sample_rate` も 0 だけを拒否する。

実測（macOS 26.6.2、AAC-LC）:
- 1 / 2 / 3ch は `bitrate = Some(128_000)` で成功する。
- 6 / 8ch は `bitrate = None` では成功するが、`bitrate = Some(128_000)` では
  `AudioConverterSetProperty(EncodeBitRate)` が status 560226676（`'!dat'`、
  `kAudioCodecUnsupportedFormatError`）で失敗する。
- サンプルレート 44,100 / 48,000 は成功する。8,000 / 96,000 / 192,000 は
  `AudioConverterNew` で失敗する。
- チャンネルレイアウト（`kAudioConverterInputChannelLayout` /
  `kAudioConverterOutputChannelLayout`）は設定していない。

README と `skills/shiguredo-audio-toolbox/SKILL.md` には、対応チャンネル数・
サンプルレートの範囲がない。また、`SKILL.md` の `encode` の説明は「1 パケット分
たまるたびに Fill を呼ぶ」と読めるが、実装は `encode` のたびに Fill を呼び、
コールバックが入力を提供するか `K_NO_MORE_INPUT` を返す。

## 設計方針

対応範囲を docs に明記する。実装の挙動は変更しない。実行時バリデーションの追加は、
対応範囲を狭める破壊的変更になり得るため、本 issue では行わない。必要なら別 issue で
検討する。

記載内容:
- 対応サンプルレート: 44,100 / 48,000。この環境で確認した値であり、OS バージョンで
  変わり得るため「少なくとも」と書く。
- チャンネル数: 1 / 2ch を推奨する。3ch 以上はビットレート指定時に失敗することが
  あり、チャンネルレイアウトも未指定である。
- `bitrate` はコーデック / チャンネル数 / サンプルレートに依存し、無効値は
  `AudioConverterSetProperty` のエラーになる。
- `SKILL.md` の `encode` の説明を、実装の「毎回 Fill を呼び、入力不足なら
  `K_NO_MORE_INPUT`」に合わせる。

## 完了条件

- README の「対応コーデック」または「動作要件」に、確認済みのサンプルレートと
  チャンネル数の制約が記載される。
- `EncoderConfig::sample_rate` / `channels` の rustdoc に同じ制約が記載される。
- `SKILL.md` の `encode` の説明が実装と一致する。
- `CHANGES.md` の develop / `### misc` に [UPDATE] で追記する。
- ソースコードと `CHANGES.md` に issue 番号を書かない。

## 解決方法

README / rustdoc / `SKILL.md` に次の文言を追加・修正する。

- 「確認済みのサンプルレートは 44,100 Hz と 48,000 Hz。8,000 Hz / 96,000 Hz /
  192,000 Hz はこの環境の AAC-LC エンコーダーでは失敗する。」
- 「3ch 以上はチャンネルレイアウトを指定していないため、出力のチャンネル順序は
  OS の既定に依存する。6ch 以上でビットレートを指定すると失敗することがある。」
- `SKILL.md` の `encode` の段落を、実装の Fill 呼び出しと `K_NO_MORE_INPUT` の
  説明に合わせる。

`CHANGES.md` の追記例:
「エンコーダーの対応サンプルレートとチャンネル数の制約を README と rustdoc に
明記する」
