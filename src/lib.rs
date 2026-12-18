//! [Hisui] 用の [Audio Toolbox] エンコーダー / デコーダー
//!
//! Apple の Audio Toolbox フレームワークの [AudioConverter] API を使用して、
//! PCM 音声データのエンコード / デコードを行う。
//!
//! AudioConverter は低レベル API であり、コンテナフォーマット（MP4 等）の解析機能を持たない。
//! そのため、入力フォーマット（サンプルレート、チャンネル数等）は呼び出し側が指定する必要がある。
//!
//! [Hisui]: https://github.com/shiguredo/hisui
//! [Audio Toolbox]: https://developer.apple.com/documentation/audiotoolbox/
//! [AudioConverter]: https://developer.apple.com/documentation/audiotoolbox/audio_converter
#![warn(missing_docs)]

// macOS 以外ではビルドを許可しない (cargo doc 時は除外)
#[cfg(all(not(target_os = "macos"), not(doc)))]
compile_error!("this crate only supports macOS");

use std::{collections::VecDeque, ffi::c_void};

mod codec_info;
mod sys;

pub use codec_info::*;

/// Audio Toolbox API のエラー
///
/// AudioConverter 等の API が返すステータスコード（OSStatus）をラップする。
/// ステータスコード 0 は成功を意味し、それ以外はエラーとなる。
#[derive(Debug)]
pub struct Error {
    /// AudioConverter API が返したステータスコード (OSStatus)
    status: i32,
    /// エラーが発生した API 関数名
    function: &'static str,
}

impl Error {
    /// ステータスコードを検査し、0 以外ならエラーを返す
    fn check(status: i32, function: &'static str) -> Result<(), Self> {
        if status == 0 {
            return Ok(());
        }
        Err(Self { status, function })
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {}() failed: status={}",
            env!("CARGO_PKG_NAME"),
            self.function,
            self.status
        )
    }
}

impl std::error::Error for Error {}

// デコーダー出力のチャンネル数（ステレオ固定）
//
// AudioConverter のデコード出力は常にステレオ（2ch）とする。
// 入力がモノラルの場合でも AudioConverter が自動的にアップミックスする。
const OUTPUT_CHANNELS: usize = 2;

// エンコーダー / デコーダーのコールバック内で「入力データが不足している」ことを示す独自エラーコード。
//
// AudioConverterFillComplexBuffer のコールバックから返すことで、
// AudioConverter に「これ以上入力がない」ことを通知する。
// 理想的にはフレームワーク側と確実に衝突しない値を選択するべきだが、
// それを記載したドキュメントが見つからなかったので、実際に動かしてみて安全そうな値を使っている。
const K_NO_MORE_INPUT: i32 = 12345;

// エンコード結果を格納するための一時バッファのサイズ（バイト数）
//
// AudioConverterFillComplexBuffer の出力バッファとして使用する。
// AAC-LC の場合、1 パケットあたりの最大サイズは通常数百バイト程度なので、
// 4096 バイトあれば十分である。
const ENCODE_BUF_SIZE: usize = 4096;

// デコード時の出力バッファサイズ（フレーム数）
//
// AudioConverterFillComplexBuffer の出力バッファとして使用する。
// AAC-LC / MP3 の 1 入力パケットあたりのフレーム数はそれぞれ 1024 / 1152 であり、5760 で十分に覆える。
//
// Opus のパケットあたり最大長（最大 120 ms までの結合）は RFC 6716 §2.1.4 に規定される。
// RFC 8251 は主に参照デコーダ実装（Appendix A）等の修正であり、同節の英語本文は変更しないと明記している。
// 48 kHz では理論上 48000 × 0.12 = 5760 フレームまであり得るため、少なくともその値を確保する。
const DECODE_BUF_FRAMES: usize = 5760;

/// 入出力 PCM のサンプル形式
///
/// エンコーダーの入力とデコーダーの出力で使う。公開 API はメソッドで分け、この列挙は内部だけが持つ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleFormat {
    /// 符号付き 16bit 整数
    I16,
    /// 32bit 浮動小数
    F32,
}

impl SampleFormat {
    /// 1 サンプルのバイト数
    fn bytes_per_sample(self) -> usize {
        match self {
            Self::I16 => size_of::<i16>(),
            Self::F32 => size_of::<f32>(),
        }
    }

    /// AudioStreamBasicDescription の mBitsPerChannel
    fn bits_per_channel(self) -> u32 {
        match self {
            Self::I16 => 16,
            Self::F32 => 32,
        }
    }

    /// インターリーブされたリニア PCM の mFormatFlags
    fn pcm_format_flags(self) -> u32 {
        match self {
            Self::I16 => sys::kAudioFormatFlagIsSignedInteger | sys::kAudioFormatFlagIsPacked,
            Self::F32 => sys::kAudioFormatFlagIsFloat | sys::kAudioFormatFlagIsPacked,
        }
    }
}

/// `AudioStreamBasicDescription` を全フィールド明示のゼロで初期化する（`zeroed().assume_init()` に依存しない）。
#[cfg(target_os = "macos")]
pub(crate) fn audio_stream_basic_description_zeroed() -> sys::AudioStreamBasicDescription {
    sys::AudioStreamBasicDescription {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

/// 1 バッファ分の `AudioBufferList` を初期化する（`zeroed().assume_init()` に依存しない）。
#[cfg(target_os = "macos")]
fn audio_buffer_list_placeholder() -> sys::AudioBufferList {
    sys::AudioBufferList {
        mNumberBuffers: 0,
        mBuffers: [sys::AudioBuffer {
            mNumberChannels: 0,
            mDataByteSize: 0,
            mData: std::ptr::null_mut(),
        }; 1],
    }
}

/// エンコーダーのコーデック種別
///
/// AudioConverter の出力フォーマット（AudioStreamBasicDescription の mFormatID）を決定する。
/// 現在は AAC-LC のみ対応しているが、将来的に他のコーデックを追加可能。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderCodec {
    /// AAC-LC (Low Complexity)
    ///
    /// mFormatID = kAudioFormatMPEG4AAC, mFormatFlags = kMPEG4Object_AAC_LC を使用する。
    /// 1 パケットあたり 1024 フレーム固定。
    AacLc,
}

/// ビットレート制御モード
///
/// AudioConverter の kAudioCodecPropertyBitRateControlMode プロパティに対応する。
/// エンコーダーがビットレートをどのように制御するかを指定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitRateControlMode {
    /// 固定ビットレート (CBR)
    ///
    /// kAudioCodecBitRateControlMode_Constant に対応する。
    /// 出力ビットレートを一定に保つ。
    Constant,
    /// 長期平均ビットレート
    ///
    /// kAudioCodecBitRateControlMode_LongTermAverage に対応する。
    /// 長期的な平均ビットレートを指定値に近づける。
    LongTermAverage,
    /// 制約付き可変ビットレート
    ///
    /// kAudioCodecBitRateControlMode_VariableConstrained に対応する。
    /// VBR だがビットレートの上限に制約を設ける。
    VariableConstrained,
    /// 可変ビットレート (VBR)
    ///
    /// kAudioCodecBitRateControlMode_Variable に対応する。
    /// 品質を一定に保ちつつビットレートを変動させる。
    Variable,
}

/// コーデック品質
///
/// AudioConverter の kAudioConverterCodecQuality プロパティに対応する。
/// エンコード品質と処理速度のトレードオフを指定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecQuality {
    /// 最低品質 / 最高速度 (kAudioConverterQuality_Min = 0)
    Min,
    /// 低品質 (kAudioConverterQuality_Low = 32)
    Low,
    /// 中品質 (kAudioConverterQuality_Medium = 64)
    Medium,
    /// 高品質 (kAudioConverterQuality_High = 96)
    High,
    /// 最高品質 / 最低速度 (kAudioConverterQuality_Max = 127)
    Max,
}

/// エンコーダーの設定
///
/// AudioConverter によるエンコード処理に必要な全パラメーターを保持する。
/// `Option` のフィールドは未指定時に AudioConverter のデフォルト値が使用される。
#[derive(Debug, Clone)]
pub struct EncoderConfig {
    /// コーデック種別
    ///
    /// AudioConverter の出力フォーマット（AudioStreamBasicDescription）を決定する。
    pub codec: EncoderCodec,

    /// 入力 PCM のサンプルレート (Hz)
    ///
    /// AudioStreamBasicDescription の mSampleRate として入力 / 出力の両方に設定される。
    /// 0 を指定するとエラーが返る。
    pub sample_rate: u32,

    /// 入力 PCM のチャンネル数
    ///
    /// AudioStreamBasicDescription の mChannelsPerFrame として入力 / 出力の両方に設定される。
    /// 0 を指定するとエラーが返る。
    pub channels: u8,

    /// ターゲットビットレート (bps)
    ///
    /// kAudioConverterEncodeBitRate プロパティに対応する。
    /// 未指定時は AudioConverter のデフォルト値が使用される。
    /// 指定可能な値はコーデック / サンプルレート / チャンネル数に依存する。
    /// 無効な値を指定するとエラーが返る。
    pub bitrate: Option<u32>,

    /// ビットレート制御モード
    ///
    /// kAudioCodecPropertyBitRateControlMode プロパティに対応する。
    /// 未指定時は AudioConverter のデフォルト値が使用される。
    pub bitrate_control_mode: Option<BitRateControlMode>,

    /// コーデック品質
    ///
    /// kAudioConverterCodecQuality プロパティに対応する。
    /// 未指定時は AudioConverter のデフォルト値が使用される。
    pub codec_quality: Option<CodecQuality>,

    /// VBR 品質 (0-127)
    ///
    /// kAudioCodecPropertySoundQualityForVBR プロパティに対応する。
    /// 0 が最低品質、127 が最高品質。
    /// `bitrate_control_mode` が `Variable` の場合に有効。
    /// 未指定時は AudioConverter のデフォルト値が使用される。
    pub vbr_quality: Option<u32>,
}

/// エンコーダー
///
/// AudioConverter を使用して PCM 音声データを圧縮フォーマットにエンコードする。
///
/// # スレッド
///
/// `Send` は実装しない。`AudioConverter` のスレッド間移動可否は Apple 公式に明記されていないため、`unsafe impl Send` を付けない。
///
/// # 使用フロー
///
/// 1. [`Encoder::new()`] でインスタンスを生成する
/// 2. [`Encoder::encode()`] で PCM データを入力する（複数回呼び出し可能）
/// 3. [`Encoder::next_frame()`] でエンコード済みフレームを取り出す
/// 4. 全データの入力が完了したら [`Encoder::finish()`] を呼び出す
/// 5. 残りのフレームを [`Encoder::next_frame()`] で取り出す
#[derive(Debug)]
pub struct Encoder {
    /// AudioConverter のインスタンス（AudioConverterRef）
    converter: sys::AudioConverterRef,
    /// エンコーダーに設定されたチャンネル数
    channels: usize,
    /// 入力 PCM のサンプル形式
    sample_format: SampleFormat,
    /// まだエンコードされていない i16 PCM（インターリーブ形式）
    pcm_buf: Vec<i16>,
    /// まだエンコードされていない f32 PCM（インターリーブ形式）
    pcm_f32: Vec<f32>,
    /// エンコード済みフレームのキュー（next_frame() で取り出される）
    encoded_frames: VecDeque<EncodedFrame>,
    /// finish() が呼ばれたかどうか
    eos: bool,
    /// i16 入力で、変換器バッファを使わないときに渡す一時バッファ
    scratch_buf: Vec<i16>,
    /// f32 入力で、変換器バッファを使わないときに渡す一時バッファ
    scratch_f32: Vec<f32>,
}

#[cfg(target_os = "macos")]
impl Encoder {
    /// エンコーダーインスタンスを生成する
    ///
    /// AudioConverterNew で入力（PCM）→ 出力（圧縮フォーマット）のコンバーターを作成し、
    /// 各種プロパティを設定する。入力は i16 のインターリーブ PCM。
    pub fn new(config: EncoderConfig) -> Result<Self, Error> {
        Self::with_format(config, SampleFormat::I16)
    }

    /// f32 のインターリーブ PCM を入力にするエンコーダーを生成する
    ///
    /// 入力のサンプル形式以外は [`Encoder::new`] と同じ。PCM は [`Encoder::encode_f32`] で渡す。
    pub fn new_f32(config: EncoderConfig) -> Result<Self, Error> {
        Self::with_format(config, SampleFormat::F32)
    }

    /// サンプル形式を指定してエンコーダーを生成する
    fn with_format(config: EncoderConfig, sample_format: SampleFormat) -> Result<Self, Error> {
        if config.sample_rate == 0 {
            return Err(Error {
                status: -50, // paramErr
                function: "Encoder::new(sample_rate)",
            });
        }
        if config.channels == 0 {
            return Err(Error {
                status: -50, // paramErr
                function: "Encoder::new(channels)",
            });
        }

        let channels = config.channels as usize;
        let sample_rate = config.sample_rate as sys::Float64;
        // PCM の 1 フレームあたりのバイト数 = チャンネル数 × サンプルサイズ
        let bytes_per_frame = (channels * sample_format.bytes_per_sample()) as sys::UInt32;

        unsafe {
            // 入力フォーマット: リニア PCM (インターリーブ。i16 または f32)
            let mut input_format = audio_stream_basic_description_zeroed();
            // 出力フォーマット: 圧縮コーデック（コーデック種別に応じて設定）
            let mut output_format = audio_stream_basic_description_zeroed();

            input_format.mSampleRate = sample_rate;
            input_format.mFormatID = sys::kAudioFormatLinearPCM;
            input_format.mFormatFlags = sample_format.pcm_format_flags();
            // PCM では mBytesPerPacket = mBytesPerFrame（1 パケット = 1 フレーム）
            input_format.mBytesPerPacket = bytes_per_frame;
            input_format.mFramesPerPacket = 1;
            input_format.mBytesPerFrame = bytes_per_frame;
            input_format.mChannelsPerFrame = channels as sys::UInt32;
            input_format.mBitsPerChannel = sample_format.bits_per_channel();

            // コーデック固有の出力フォーマット設定
            match config.codec {
                EncoderCodec::AacLc => {
                    // 以下の Table 2-6 が参考になる:
                    // https://developer.apple.com/library/archive/documentation/MusicAudio/Reference/CAFSpec/CAF_spec/CAF_spec.html
                    output_format.mSampleRate = sample_rate;
                    output_format.mFormatID = sys::kAudioFormatMPEG4AAC;
                    output_format.mFormatFlags = sys::kMPEG4Object_AAC_LC;
                    output_format.mChannelsPerFrame = channels as sys::UInt32;
                    // 圧縮フォーマットではビット深度は不定
                    output_format.mBitsPerChannel = 0;
                    // AAC-LC は 1 パケットあたり 1024 フレーム固定
                    output_format.mFramesPerPacket = 1024;
                    // 圧縮フォーマットではパケットサイズは可変
                    output_format.mBytesPerPacket = 0;
                }
            }

            let mut converter = std::ptr::null_mut();
            let status = sys::AudioConverterNew(&input_format, &output_format, &mut converter);
            Error::check(status, "AudioConverterNew")?;
            // AudioConverterNew が成功しても null が返る可能性に備える
            //
            // null に対する AudioConverterDispose の挙動は Apple ドキュメントに明記されていないため、
            // null の場合は AudioConverterDispose を呼ばずにエラーを返す。
            if converter.is_null() {
                return Err(Error {
                    status: sys::kAudio_ParamError,
                    function: "AudioConverterNew",
                });
            }

            // 先に Self を組み立てておく
            //
            // 以降の AudioConverterSetProperty が失敗して早期 return しても、
            // ローカルの Self の Drop が AudioConverterDispose を呼ぶためリークしない。
            let encoder = Self {
                converter,
                channels,
                sample_format,
                pcm_buf: Vec::new(),
                pcm_f32: Vec::new(),
                encoded_frames: VecDeque::new(),
                eos: false,
                scratch_buf: Vec::new(),
                scratch_f32: Vec::new(),
            };

            // ビットレート制御モード設定
            //
            // ビットレート設定より先に制御モードを設定する必要がある。
            // 制御モードによって有効なビットレート範囲が変わるため。
            if let Some(mode) = config.bitrate_control_mode {
                let value: u32 = match mode {
                    BitRateControlMode::Constant => sys::kAudioCodecBitRateControlMode_Constant,
                    BitRateControlMode::LongTermAverage => {
                        sys::kAudioCodecBitRateControlMode_LongTermAverage
                    }
                    BitRateControlMode::VariableConstrained => {
                        sys::kAudioCodecBitRateControlMode_VariableConstrained
                    }
                    BitRateControlMode::Variable => sys::kAudioCodecBitRateControlMode_Variable,
                };
                let status = sys::AudioConverterSetProperty(
                    encoder.converter,
                    sys::kAudioCodecPropertyBitRateControlMode,
                    size_of::<u32>() as sys::UInt32,
                    (&value as *const u32).cast(),
                );
                Error::check(status, "AudioConverterSetProperty(BitRateControlMode)")?;
            }

            // ビットレート設定
            if let Some(bitrate) = config.bitrate {
                let status = sys::AudioConverterSetProperty(
                    encoder.converter,
                    sys::kAudioConverterEncodeBitRate,
                    size_of::<u32>() as sys::UInt32,
                    (&bitrate as *const u32).cast(),
                );
                Error::check(status, "AudioConverterSetProperty(EncodeBitRate)")?;
            }

            // コーデック品質設定
            if let Some(quality) = config.codec_quality {
                let value: u32 = match quality {
                    CodecQuality::Min => sys::kAudioConverterQuality_Min,
                    CodecQuality::Low => sys::kAudioConverterQuality_Low,
                    CodecQuality::Medium => sys::kAudioConverterQuality_Medium,
                    CodecQuality::High => sys::kAudioConverterQuality_High,
                    CodecQuality::Max => sys::kAudioConverterQuality_Max,
                };
                let status = sys::AudioConverterSetProperty(
                    encoder.converter,
                    sys::kAudioConverterCodecQuality,
                    size_of::<u32>() as sys::UInt32,
                    (&value as *const u32).cast(),
                );
                Error::check(status, "AudioConverterSetProperty(CodecQuality)")?;
            }

            // VBR 品質設定
            if let Some(vbr_quality) = config.vbr_quality {
                let status = sys::AudioConverterSetProperty(
                    encoder.converter,
                    sys::kAudioCodecPropertySoundQualityForVBR,
                    size_of::<u32>() as sys::UInt32,
                    (&vbr_quality as *const u32).cast(),
                );
                Error::check(status, "AudioConverterSetProperty(SoundQualityForVBR)")?;
            }

            Ok(encoder)
        }
    }

    /// PCM 音声データをエンコードする
    ///
    /// インターリーブ形式の i16 PCM データを受け取り、内部バッファに蓄積する。
    /// 十分なサンプルが蓄積されると AudioConverter がエンコードを実行する。
    /// エンコード結果は [`Encoder::next_frame()`] で取得できる。
    ///
    /// [`Encoder::finish`] の後に呼ぶと、入力をバッファへ追加せず [`Error`] を返す。
    /// 終端後の変換器は追加入力からフレームを生成しないため。
    /// [`Encoder::new_f32`] で作ったエンコーダーに対して呼ぶと [`Error`] を返す。
    pub fn encode(&mut self, pcm: &[i16]) -> Result<(), Error> {
        if self.sample_format != SampleFormat::I16 {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode(sample format)",
            });
        }
        if self.eos {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode(finished)",
            });
        }
        self.pcm_buf.extend_from_slice(pcm);
        self.push_encoded()
    }

    /// インターリーブ形式の f32 PCM をエンコードする
    ///
    /// [`Encoder::new_f32`] で作ったエンコーダーに対して使う。
    /// サンプル数はチャンネル数の倍数でなければならない。
    /// [`Encoder::finish`] の後に呼ぶと、入力をバッファへ追加せず [`Error`] を返す。
    pub fn encode_f32(&mut self, pcm: &[f32]) -> Result<(), Error> {
        if self.sample_format != SampleFormat::F32 {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode_f32(sample format)",
            });
        }
        if self.eos {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode_f32(finished)",
            });
        }
        if !pcm.len().is_multiple_of(self.channels) {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode_f32(alignment)",
            });
        }
        self.pcm_f32.extend_from_slice(pcm);
        self.push_encoded()
    }

    /// エンコーダーに、これ以上データが来ないことを伝える
    ///
    /// 内部バッファに残っている PCM データをすべてエンコードする。
    /// 残りのエンコード結果は [`Encoder::next_frame()`] で取得できる。
    pub fn finish(&mut self) -> Result<(), Error> {
        self.eos = true;
        self.push_encoded()
    }

    /// encode_impl が返すフレームをキューへ積む
    fn push_encoded(&mut self) -> Result<(), Error> {
        while let Some(frame) = self.encode_impl()? {
            self.encoded_frames.push_back(frame);
        }
        Ok(())
    }

    /// 未エンコードのサンプル数（インターリーブ後の要素数）
    fn pending_samples(&self) -> usize {
        match self.sample_format {
            SampleFormat::I16 => self.pcm_buf.len(),
            SampleFormat::F32 => self.pcm_f32.len(),
        }
    }

    /// 入力 PCM を変換器のバッファ、または自前バッファへコピーし、渡すポインタを返す
    ///
    /// `provided` が null でなく、かつ `capacity` が `size` 以上のときだけ `provided` へ書き込む。
    ///
    /// # Safety
    ///
    /// `provided` が null でない場合、少なくとも `capacity` バイトの書き込み可能な領域を指していること。
    unsafe fn copy_input(
        &mut self,
        num_samples: usize,
        provided: *mut c_void,
        capacity: usize,
        size: usize,
    ) -> *mut c_void {
        let use_scratch = provided.is_null() || capacity < size;
        match self.sample_format {
            SampleFormat::I16 => {
                if use_scratch {
                    self.scratch_buf.clear();
                    self.scratch_buf
                        .extend_from_slice(&self.pcm_buf[..num_samples]);
                    self.scratch_buf.as_mut_ptr().cast()
                } else {
                    unsafe {
                        std::slice::from_raw_parts_mut(provided.cast::<i16>(), num_samples)
                            .copy_from_slice(&self.pcm_buf[..num_samples]);
                    }
                    provided
                }
            }
            SampleFormat::F32 => {
                if use_scratch {
                    self.scratch_f32.clear();
                    self.scratch_f32
                        .extend_from_slice(&self.pcm_f32[..num_samples]);
                    self.scratch_f32.as_mut_ptr().cast()
                } else {
                    unsafe {
                        std::slice::from_raw_parts_mut(provided.cast::<f32>(), num_samples)
                            .copy_from_slice(&self.pcm_f32[..num_samples]);
                    }
                    provided
                }
            }
        }
    }

    /// 提供済みの入力サンプルを捨てる
    fn drain_input(&mut self, count: usize) {
        match self.sample_format {
            SampleFormat::I16 => {
                self.pcm_buf.drain(0..count);
            }
            SampleFormat::F32 => {
                self.pcm_f32.drain(0..count);
            }
        }
    }

    /// エンコード済みのフレームを取り出す
    ///
    /// エンコード結果がない場合は `None` を返す。
    pub fn next_frame(&mut self) -> Option<EncodedFrame> {
        self.encoded_frames.pop_front()
    }

    /// AudioConverterFillComplexBuffer を呼び出して 1 パケット分のエンコードを試みる
    ///
    /// エンコードに十分なサンプルがない場合（かつ finish() が呼ばれていない場合）は
    /// コールバックから K_NO_MORE_INPUT を返すことで処理を中断し、None を返す。
    fn encode_impl(&mut self) -> Result<Option<EncodedFrame>, Error> {
        let mut encoded_data = [0; ENCODE_BUF_SIZE];
        // 1 回の呼び出しで 1 パケットのみ要求する
        let mut io_packets = 1;
        let mut output_buffer_list = audio_buffer_list_placeholder();
        output_buffer_list.mNumberBuffers = 1;
        output_buffer_list.mBuffers[0].mNumberChannels = self.channels as sys::UInt32;
        output_buffer_list.mBuffers[0].mData = encoded_data.as_mut_ptr().cast();
        output_buffer_list.mBuffers[0].mDataByteSize = encoded_data.len() as u32;

        // エンコード前のサンプル数を記録（エンコード後に消費されたサンプル数を計算するため）
        let old_samples = self.pending_samples() / self.channels;
        let status = unsafe {
            sys::AudioConverterFillComplexBuffer(
                self.converter,
                Some(Self::callback),
                (self as *mut Self).cast(),
                &mut io_packets,
                &mut output_buffer_list,
                std::ptr::null_mut(),
            )
        };
        // コールバックがエラーを返しても、変換器は既に生成した出力を mDataByteSize に書いて返す。
        // K_NO_MORE_INPUT のときも size を読み、出力がある場合はフレームとして返す。
        // size が 0 のときだけ None にし、出力のない再入でループしないようにする。
        let size = output_buffer_list.mBuffers[0].mDataByteSize as usize;
        if status == K_NO_MORE_INPUT {
            if size == 0 {
                return Ok(None);
            }
        } else {
            Error::check(status, "AudioConverterFillComplexBuffer")?;
        }
        if size == 0 {
            return Ok(None);
        }
        if size > ENCODE_BUF_SIZE {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Encoder::encode_impl(mDataByteSize)",
            });
        }
        Ok(Some(EncodedFrame {
            data: encoded_data[..size].to_vec(),
            // 消費されたサンプル数 = エンコード前のサンプル数 - エンコード後の残りサンプル数
            samples: old_samples - (self.pending_samples() / self.channels),
        }))
    }

    /// AudioConverterFillComplexBuffer のコールバック（エンコーダー用）
    ///
    /// AudioConverter がエンコード用の入力 PCM データを要求する際に呼び出される。
    /// pcm_buf から要求されたサンプル数分のデータを AudioConverter に渡す。
    ///
    /// # 注意
    ///
    /// Video Toolbox とは異なり、Audio Toolbox ではコールバックが
    /// AudioConverterFillComplexBuffer と同じスレッド内で同期的に実行される。
    unsafe extern "C" fn callback(
        _in_audio_converter: sys::AudioConverterRef,
        io_number_data_packets: *mut u32,
        io_data: *mut sys::AudioBufferList,
        _out_data_packet_description: *mut *mut sys::AudioStreamPacketDescription,
        in_user_data: *mut c_void,
    ) -> i32 {
        unsafe {
            let param_err = sys::kAudio_ParamError;
            if in_user_data.is_null() || io_number_data_packets.is_null() || io_data.is_null() {
                // io_number_data_packets が有効なら 0 をセットする（Apple のコールバック契約）
                if !io_number_data_packets.is_null() {
                    *io_number_data_packets = 0;
                }
                return param_err;
            }
            let this: &mut Encoder = &mut *(in_user_data as *mut Encoder);
            let channels = this.channels;
            let packets = *io_number_data_packets;

            let need_samples = match (packets as usize).checked_mul(channels) {
                Some(n) => n,
                None => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };
            // 要求されたパケット数分の PCM データがバッファにあるか確認する。
            // finish() が呼ばれていない場合はデータ不足として K_NO_MORE_INPUT を返す。
            // finish() 後は残りのデータで処理を続ける。
            if !this.eos && this.pending_samples() < need_samples {
                *io_number_data_packets = 0;
                return K_NO_MORE_INPUT;
            }

            let max_packets = this.pending_samples() / channels;
            let max_packets_u32 = match u32::try_from(max_packets) {
                Ok(v) => v,
                Err(_) => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };
            // 実際に提供可能なパケット数に調整する
            *io_number_data_packets = packets.min(max_packets_u32);

            let packets = *io_number_data_packets;
            let io_data = &mut *io_data;
            let ch_u32 = match u32::try_from(channels) {
                Ok(v) => v,
                Err(_) => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };
            let bps = this.sample_format.bytes_per_sample() as u32;
            // バイト数 = パケット数 × チャンネル数 × サンプルサイズ
            let size = match packets.checked_mul(ch_u32).and_then(|x| x.checked_mul(bps)) {
                Some(s) => s,
                None => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };
            io_data.mNumberBuffers = 1;
            io_data.mBuffers[0].mNumberChannels = channels as sys::UInt32;

            // pcm_buf の先頭から必要なサンプル数分を AudioConverter のバッファにコピーする
            let num_samples = (size / bps) as usize;
            if num_samples > 0 {
                // AudioConverter.h では、mData が NULL または mDataByteSize が 0 のバッファは空で、
                // コールバックが自前のバッファを提供する。入口の mDataByteSize は容量なので、
                // 容量が書き込み量未満のときは変換器のバッファへ書き込まない。
                let capacity = io_data.mBuffers[0].mDataByteSize as usize;
                let provided = io_data.mBuffers[0].mData;
                io_data.mBuffers[0].mData =
                    this.copy_input(num_samples, provided, capacity, size as usize);
            }

            io_data.mBuffers[0].mDataByteSize = size;
            // コピー済みのデータをバッファから削除する
            let drain_end = match (packets as usize).checked_mul(channels) {
                Some(n) if n <= this.pending_samples() => n,
                _ => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };
            this.drain_input(drain_end);
        }
        sys::noErr as i32
    }
}

#[cfg(target_os = "macos")]
impl Drop for Encoder {
    fn drop(&mut self) {
        // AudioConverter のリソースを解放する
        unsafe {
            sys::AudioConverterDispose(self.converter);
        }
    }
}

// AudioConverter / AudioConverterRef は Apple 公式にスレッド間の移動可否が明記されていない。
// `unsafe impl Send` を sound に正当化する根拠が取れないため、`Send` は実装しない（`!Send`）。

/// エンコードされた音声フレーム
///
/// 1 回のエンコードで生成される圧縮データとメタデータを保持する。
#[derive(Debug)]
pub struct EncodedFrame {
    /// 圧縮データ（コーデック固有のフォーマット）
    pub data: Vec<u8>,

    /// このフレームに含まれている PCM サンプル数（チャンネルあたり）
    ///
    /// AAC-LC の場合は通常 1024。
    pub samples: usize,
}

/// デコーダーのコーデック種別
///
/// AudioConverter の入力フォーマット（AudioStreamBasicDescription の mFormatID）を決定する。
/// AudioConverter API がサポートするコーデックのみ対応している。
/// FLAC は AudioConverter では非対応のため含まれていない（ExtAudioFile API が必要）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderCodec {
    /// AAC-LC (Low Complexity)
    ///
    /// mFormatID = kAudioFormatMPEG4AAC, mFormatFlags = kMPEG4Object_AAC_LC を使用する。
    /// 1 パケットあたり 1024 フレーム固定。
    AacLc,
    /// MP3 (MPEG Audio Layer 3)
    ///
    /// mFormatID = kAudioFormatMPEGLayer3 を使用する。
    /// 1 パケットあたり 1152 フレーム固定。
    Mp3,
    /// Opus
    ///
    /// mFormatID = kAudioFormatOpus を使用する。
    /// パケットあたりのフレーム数は可変（mFramesPerPacket = 0）。
    Opus,
}

#[cfg(target_os = "macos")]
impl DecoderCodec {
    /// AudioStreamBasicDescription の mFormatID を返す
    fn format_id(self) -> u32 {
        match self {
            Self::AacLc => sys::kAudioFormatMPEG4AAC,
            Self::Mp3 => sys::kAudioFormatMPEGLayer3,
            Self::Opus => sys::kAudioFormatOpus,
        }
    }

    /// AudioStreamBasicDescription の mFormatFlags を返す
    ///
    /// AAC-LC のみプロファイル情報（kMPEG4Object_AAC_LC）を設定する。
    /// MP3 / Opus はフラグ不要のため 0 を返す。
    fn format_flags(self) -> u32 {
        match self {
            Self::AacLc => sys::kMPEG4Object_AAC_LC,
            _ => 0,
        }
    }

    /// AudioStreamBasicDescription の mFramesPerPacket を返す
    ///
    /// 圧縮フォーマットでは 1 パケットに含まれるフレーム数が固定されている場合がある。
    /// 可変長の場合は 0 を設定する。
    fn frames_per_packet(self) -> u32 {
        match self {
            Self::AacLc => 1024,
            Self::Mp3 => 1152,
            // Opus は可変長パケットなので 0 を設定する
            Self::Opus => 0,
        }
    }
}

/// デコーダーの設定
///
/// AudioConverter によるデコード処理に必要なパラメーターを保持する。
///
/// AudioConverter は低レベル API であり、コンテナフォーマット（MP4 等）の解析機能を持たない。
/// そのため、入力フォーマット（サンプルレート、チャンネル数）は呼び出し側が指定する必要がある。
///
/// AAC / MP3 / Opus いずれも AudioConverter のデコーダーにコーデック固有の設定項目はない。
#[derive(Debug, Clone)]
pub struct DecoderConfig {
    /// コーデック種別
    ///
    /// AudioConverter の入力フォーマット（AudioStreamBasicDescription）を決定する。
    pub codec: DecoderCodec,

    /// 入力のサンプルレート (Hz)
    ///
    /// AudioStreamBasicDescription の mSampleRate として設定される。
    /// 出力のサンプルレートもこの値と同じになる（リサンプリングは行わない）。
    pub input_sample_rate: u32,

    /// 入力のチャンネル数
    ///
    /// AudioStreamBasicDescription の mChannelsPerFrame として設定される。
    /// [`Decoder::new`] の出力はステレオ (2ch) の i16 で、[`Decoder::new_f32`] の出力チャンネル数は
    /// 引数で指定する。入力と異なる場合は AudioConverter がチャンネルミックスを行う。
    /// 0 を指定するとエラーが返る。
    pub input_channels: u8,
}

/// デコーダー
///
/// AudioConverter を使用して圧縮音声データを PCM にデコードする。
/// [`Decoder::new`] の出力はステレオ (2ch) の i16 で、[`Decoder::new_f32`] の出力は指定したチャンネル数の f32。
///
/// # スレッド
///
/// `Send` は実装しない。`AudioConverter` のスレッド間移動可否は Apple 公式に明記されていないため、`unsafe impl Send` を付けない。
///
/// # 使用フロー
///
/// 1. [`Decoder::new()`] でインスタンスを生成する
/// 2. [`Decoder::decode()`] で **1 パケット分**の圧縮データを入力する（1 回につき 1 パケット。前のパケットを
///    [`Decoder::next_frame()`] で消費するまで、再度 `decode` してはならない）
/// 3. [`Decoder::next_frame()`] または [`Decoder::next_frame_f32()`] でデコード済み PCM を取り出す（`Ok(None)` になるまで繰り返す）
/// 4. 複数パケットがある場合は 2〜3 を繰り返す
/// 5. 全データの入力が完了したら [`Decoder::finish()`] を呼び出す
/// 6. 残りの PCM を [`Decoder::next_frame()`] で取り出す
#[derive(Debug)]
pub struct Decoder {
    /// AudioConverter のインスタンス（AudioConverterRef）
    converter: sys::AudioConverterRef,
    /// 次の `next_frame` までに渡す未処理パケット（高々 1 パケット分）
    encoded_buf: Vec<u8>,
    /// finish() が呼ばれたかどうか
    eos: bool,
    /// AudioConverterFillComplexBuffer のコールバックで使用するパケット記述情報
    ///
    /// 圧縮フォーマットでは各パケットのサイズが可変なため、
    /// AudioStreamPacketDescription でパケットの位置とサイズを通知する必要がある。
    /// Box で確保しているのは、コールバック内でポインタを返す必要があるため。
    packet_desc: Box<sys::AudioStreamPacketDescription>,
    /// 入力のチャンネル数（コールバック内で使用）
    input_channels: u8,
    /// 出力 PCM のサンプル形式
    output_format: SampleFormat,
    /// 出力のチャンネル数
    output_channels: usize,
    /// 現在の decode_impl 呼び出しですでにパケットを提供したかどうか
    ///
    /// AudioConverterFillComplexBuffer が 1 回の呼び出しでコールバックを複数回呼んだ場合、
    /// 同じ入力パケットを 2 回目以降に再提供しないようにするためのフラグ。
    /// decode_impl 開始時に false にリセットし、コールバックで 1 パケット提供後に true にする。
    packet_provided_in_this_fill: bool,
}

#[cfg(target_os = "macos")]
impl Decoder {
    /// デコーダーインスタンスを生成する
    ///
    /// AudioConverterNew で入力（圧縮フォーマット）→ 出力（PCM）のコンバーターを作成する。
    /// 出力チャネル数はステレオ固定で、サンプル形式は i16。サンプルレートは入力と同じとなる。
    pub fn new(config: DecoderConfig) -> Result<Self, Error> {
        Self::with_output(config, SampleFormat::I16, OUTPUT_CHANNELS)
    }

    /// f32 のインターリーブ PCM を、指定したチャンネル数で出力するデコーダーを生成する
    ///
    /// `output_channels` が 0 のときはエラーを返す。入力チャンネル数と異なる場合は
    /// AudioConverter がチャンネルミックスを行う。PCM は [`Decoder::next_frame_f32`] で取り出す。
    pub fn new_f32(config: DecoderConfig, output_channels: u8) -> Result<Self, Error> {
        if output_channels == 0 {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Decoder::new_f32(output_channels)",
            });
        }
        Self::with_output(config, SampleFormat::F32, output_channels as usize)
    }

    /// 出力のサンプル形式とチャンネル数を指定してデコーダーを生成する
    fn with_output(
        config: DecoderConfig,
        output_format: SampleFormat,
        output_channels: usize,
    ) -> Result<Self, Error> {
        if config.input_sample_rate == 0 {
            return Err(Error {
                status: -50, // paramErr
                function: "Decoder::new(input_sample_rate)",
            });
        }
        if config.input_channels == 0 {
            return Err(Error {
                status: -50, // paramErr
                function: "Decoder::new(input_channels)",
            });
        }

        unsafe {
            // 入力フォーマット: 圧縮コーデック
            let mut input_format = audio_stream_basic_description_zeroed();
            // 出力フォーマット: リニア PCM (インターリーブ)
            let mut output_asbd = audio_stream_basic_description_zeroed();

            // 入力フォーマットの設定
            //
            // 圧縮フォーマットでは mBitsPerChannel = 0, mBytesPerPacket = 0 とする。
            // これらは可変であり、AudioConverter が内部で処理する。
            input_format.mSampleRate = config.input_sample_rate as f64;
            input_format.mFormatID = config.codec.format_id();
            input_format.mFormatFlags = config.codec.format_flags();
            input_format.mChannelsPerFrame = config.input_channels as sys::UInt32;
            input_format.mFramesPerPacket = config.codec.frames_per_packet();
            input_format.mBitsPerChannel = 0;
            input_format.mBytesPerPacket = 0;

            // 出力フォーマットの設定
            let output_bytes_per_frame =
                (output_channels * output_format.bytes_per_sample()) as sys::UInt32;
            output_asbd.mFormatID = sys::kAudioFormatLinearPCM;
            output_asbd.mFormatFlags = output_format.pcm_format_flags();
            output_asbd.mBytesPerPacket = output_bytes_per_frame;
            output_asbd.mFramesPerPacket = 1;
            output_asbd.mBytesPerFrame = output_bytes_per_frame;
            output_asbd.mChannelsPerFrame = output_channels as sys::UInt32;
            output_asbd.mBitsPerChannel = output_format.bits_per_channel();

            // 出力サンプルレートは入力に合わせる
            //
            // 固定値にすると AudioConverter がリサンプリングを行い、
            // デコード後の音声が変になることがあるため。
            output_asbd.mSampleRate = config.input_sample_rate as f64;

            let mut converter = std::ptr::null_mut();
            let status = sys::AudioConverterNew(&input_format, &output_asbd, &mut converter);
            Error::check(status, "AudioConverterNew")?;

            Ok(Self {
                converter,
                encoded_buf: Vec::new(),
                eos: false,
                // コールバック内でポインタを返すため Box で確保する
                packet_desc: Box::new(sys::AudioStreamPacketDescription {
                    mStartOffset: 0,
                    mVariableFramesInPacket: 0,
                    mDataByteSize: 0,
                }),
                input_channels: config.input_channels,
                output_format,
                output_channels,
                packet_provided_in_this_fill: false,
            })
        }
    }

    /// 圧縮データをデコーダーに入力する
    ///
    /// 1 回の呼び出しで 1 パケット分のデータを渡す。
    /// 実際のデコード処理は [`Decoder::next_frame()`] 呼び出し時に行われる。
    ///
    /// 前回の `decode` で入力したパケットが [`Decoder::next_frame()`] により消費されるまで、
    /// 再度 `decode` すると [`Error`] を返す（連結による誤デコードを防ぐ）。
    ///
    /// [`Decoder::next_frame()`] がエラーを返した場合でも、当該パケットが消費されたか否かに
    /// 関わらず入力バッファはクリアされ（消費状況は不明）、以降は新しいパケットの `decode` から再開できる。
    pub fn decode(&mut self, encoded: &[u8]) -> Result<(), Error> {
        if !self.encoded_buf.is_empty() {
            return Err(Error {
                status: -50, // paramErr
                function: "Decoder::decode(previous packet not consumed)",
            });
        }
        self.encoded_buf.extend_from_slice(encoded);
        Ok(())
    }

    /// デコーダーに、これ以上データが来ないことを伝える
    pub fn finish(&mut self) -> Result<(), Error> {
        self.eos = true;
        Ok(())
    }

    /// デコードされた PCM データを取得する
    ///
    /// `Ok(Some(pcm))` が返される間はこのメソッドをループして呼び出す。
    /// `Ok(None)` が返されたら、それ以上デコード結果がないことを意味する。
    ///
    /// 返される `Vec<i16>` はインターリーブ形式の PCM。チャンネル数は生成時の出力チャンネル数で、
    /// [`Decoder::new`] ではステレオ。
    /// [`Decoder::new_f32`] で作ったデコーダーに対して呼ぶと [`Error`] を返す。その場合は入力を消費しない。
    ///
    /// エラー時には当該パケットが消費されたか否かに関わらず入力バッファがクリアされ
    /// （消費状況は不明）、以降は新しいパケットの [`Decoder::decode()`] から再開できる。
    pub fn next_frame(&mut self) -> Result<Option<Vec<i16>>, Error> {
        if self.output_format != SampleFormat::I16 {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Decoder::next_frame(sample format)",
            });
        }
        let Some(raw) = self.decode_impl()? else {
            return Ok(None);
        };
        let mut pcm = Vec::new();
        for chunk in raw.chunks_exact(size_of::<i16>()) {
            pcm.push(i16::from_ne_bytes([chunk[0], chunk[1]]));
        }
        Ok(Some(pcm))
    }

    /// デコードされた f32 PCM を取得する
    ///
    /// [`Decoder::new_f32`] で作ったデコーダーに対して使う。返される `Vec<f32>` はインターリーブ形式で、
    /// チャンネル数は `output_channels`。
    /// [`Decoder::new`] で作ったデコーダーに対して呼ぶと [`Error`] を返す。その場合は入力を消費しない。
    pub fn next_frame_f32(&mut self) -> Result<Option<Vec<f32>>, Error> {
        if self.output_format != SampleFormat::F32 {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Decoder::next_frame_f32(sample format)",
            });
        }
        let Some(raw) = self.decode_impl()? else {
            return Ok(None);
        };
        let mut pcm = Vec::new();
        for chunk in raw.chunks_exact(size_of::<f32>()) {
            pcm.push(f32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        Ok(Some(pcm))
    }

    /// AudioConverterFillComplexBuffer を呼び出してデコードを実行する
    ///
    /// 返るバイト列は出力サンプル形式のネイティブエンディアン PCM。
    fn decode_impl(&mut self) -> Result<Option<Vec<u8>>, Error> {
        // 1 回の AudioConverterFillComplexBuffer 呼び出し内で
        // 同じパケットを複数回提供しないようにリセットする
        self.packet_provided_in_this_fill = false;

        // finish() 後かつ入力がない場合は、これ以上デコード結果がない
        if self.eos && self.encoded_buf.is_empty() {
            return Ok(None);
        }

        // 出力バッファ: DECODE_BUF_FRAMES フレーム分。サンプル形式とチャンネル数は生成時の指定
        let sample_bytes = self.output_format.bytes_per_sample();
        let mut pcm_buf = vec![0u8; DECODE_BUF_FRAMES * self.output_channels * sample_bytes];

        let mut io_packets = DECODE_BUF_FRAMES as u32;

        let mut output_buffer_list = audio_buffer_list_placeholder();
        output_buffer_list.mNumberBuffers = 1;
        output_buffer_list.mBuffers[0].mNumberChannels = self.output_channels as sys::UInt32;
        output_buffer_list.mBuffers[0].mData = pcm_buf.as_mut_ptr().cast();
        output_buffer_list.mBuffers[0].mDataByteSize = pcm_buf.len() as u32;

        let status = unsafe {
            sys::AudioConverterFillComplexBuffer(
                self.converter,
                Some(Self::callback),
                (self as *mut Self).cast(),
                &mut io_packets,
                &mut output_buffer_list,
                std::ptr::null_mut(),
            )
        };
        // コールバックが K_NO_MORE_INPUT を返した場合でも、
        // 既に供給された 1 パケットから生成可能な出力が output_buffer_list に残っている可能性がある。
        // そのため 0 または K_NO_MORE_INPUT 以外のステータスだけをエラーとする。
        // デコード処理を試行した以上、入力バッファは消費済みとして扱う。
        //
        // API はエラー時に入力パケットが消費されたか否かを通知しない。
        // 未クリアのままだと以降の decode が previous packet not consumed で
        // 永久に弾かれるため、消費済みとみなしてクリアするのが本実装の方針である。
        self.encoded_buf.clear();

        if status != 0 && status != K_NO_MORE_INPUT {
            return Err(Error {
                status,
                function: "AudioConverterFillComplexBuffer",
            });
        }

        let byte_size = output_buffer_list.mBuffers[0].mDataByteSize as usize;
        if byte_size > pcm_buf.len() {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Decoder::decode_impl(mDataByteSize)",
            });
        }
        if !byte_size.is_multiple_of(sample_bytes) {
            return Err(Error {
                status: sys::kAudio_ParamError,
                function: "Decoder::decode_impl(mDataByteSize alignment)",
            });
        }
        if byte_size == 0 {
            return Ok(None);
        }

        pcm_buf.truncate(byte_size);
        Ok(Some(pcm_buf))
    }

    /// AudioConverterFillComplexBuffer のコールバック（デコーダー用）
    ///
    /// AudioConverter がデコード用の圧縮入力データを要求する際に呼び出される。
    /// encoded_buf のデータを AudioConverter に渡す。
    ///
    /// # 注意
    ///
    /// Video Toolbox とは異なり、Audio Toolbox ではコールバックが
    /// AudioConverterFillComplexBuffer と同じスレッド内で同期的に実行される。
    unsafe extern "C" fn callback(
        _in_audio_converter: sys::AudioConverterRef,
        io_number_data_packets: *mut u32,
        io_data: *mut sys::AudioBufferList,
        out_data_packet_description: *mut *mut sys::AudioStreamPacketDescription,
        in_user_data: *mut c_void,
    ) -> i32 {
        unsafe {
            let param_err = sys::kAudio_ParamError;
            if in_user_data.is_null() || io_number_data_packets.is_null() || io_data.is_null() {
                // io_number_data_packets が有効なら 0 をセットする（Apple のコールバック契約）
                if !io_number_data_packets.is_null() {
                    *io_number_data_packets = 0;
                }
                return param_err;
            }
            let this: &mut Decoder = &mut *(in_user_data as *mut Decoder);

            // 要求が 0 パケットのときはデータを指さない。
            // 指したうえで提供済みにすると、decode_impl が入力を捨てる。
            let requested_packets = *io_number_data_packets;
            if requested_packets == 0 {
                *io_number_data_packets = 0;
                return sys::noErr as i32;
            }

            // 同じ decode_impl 呼び出し内で既にパケットを提供済みの場合、
            // 残っている encoded_buf を誤って再提供しないように追加入力不足を通知する。
            if this.packet_provided_in_this_fill {
                // 同じ fill 呼び出し内で既に 1 パケットを提供済みなので、
                // これ以上入力がないことを AudioConverter に伝える。
                // mNumberBuffers は AudioConverter から渡された構造体の構造を維持するため 1 のままとし、
                // 提供するパケット数、バッファサイズ、パケット記述を 0 / null に設定する。
                *io_number_data_packets = 0;
                let io_data = &mut *io_data;
                io_data.mBuffers[0].mDataByteSize = 0;
                io_data.mBuffers[0].mData = std::ptr::null_mut();
                if !out_data_packet_description.is_null() {
                    *out_data_packet_description = std::ptr::null_mut();
                }
                return K_NO_MORE_INPUT;
            }

            if this.encoded_buf.is_empty() {
                if this.eos {
                    // finish() 後かつデータなし → 正常終了を通知する
                    *io_number_data_packets = 0;
                    return sys::noErr as i32;
                }
                // データ不足 → K_NO_MORE_INPUT を返して処理を中断する
                *io_number_data_packets = 0;
                return K_NO_MORE_INPUT;
            }

            // 入力は 1 パケット分のみ（decode が連結を許さないため encoded_buf は 1 パケット相当）
            *io_number_data_packets = requested_packets.min(1);

            let byte_size_u32 = match u32::try_from(this.encoded_buf.len()) {
                Ok(v) => v,
                Err(_) => {
                    *io_number_data_packets = 0;
                    return param_err;
                }
            };

            let io_data = &mut *io_data;
            io_data.mNumberBuffers = 1;
            io_data.mBuffers[0].mNumberChannels = this.input_channels as sys::UInt32;
            // encoded_buf のポインタを直接渡す（コピーは発生しない）
            io_data.mBuffers[0].mData = this.encoded_buf.as_mut_ptr().cast();
            io_data.mBuffers[0].mDataByteSize = byte_size_u32;

            // パケット記述情報の設定
            //
            // 圧縮フォーマットではパケットサイズが可変なため、
            // AudioStreamPacketDescription で各パケットの位置とサイズを通知する必要がある。
            // out_data_packet_description が null でない場合のみ設定する
            // （PCM 等の固定サイズフォーマットでは null が渡される）。
            if !out_data_packet_description.is_null() {
                this.packet_desc.mStartOffset = 0;
                this.packet_desc.mVariableFramesInPacket = 0;
                this.packet_desc.mDataByteSize = byte_size_u32;

                *out_data_packet_description = &mut *this.packet_desc as *mut _;
            }

            // 1 パケットを提供したことを記録し、同じ fill 呼び出し内での再提供を防ぐ
            this.packet_provided_in_this_fill = true;
        }
        sys::noErr as i32
    }
}

#[cfg(target_os = "macos")]
impl Drop for Decoder {
    fn drop(&mut self) {
        // AudioConverter のリソースを解放する
        unsafe {
            sys::AudioConverterDispose(self.converter);
        }
    }
}

// AudioConverter / AudioConverterRef は Apple 公式にスレッド間の移動可否が明記されていない。
// `unsafe impl Send` を sound に正当化する根拠が取れないため、`Send` は実装しない（`!Send`）。

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SAMPLE_RATE: u32 = 48000;
    const TEST_CHANNELS: u8 = 2;

    fn encoder_config(bitrate: Option<u32>) -> EncoderConfig {
        EncoderConfig {
            codec: EncoderCodec::AacLc,
            sample_rate: TEST_SAMPLE_RATE,
            channels: TEST_CHANNELS,
            bitrate,
            bitrate_control_mode: None,
            codec_quality: None,
            vbr_quality: None,
        }
    }

    #[test]
    fn init_encoder() {
        // ビットレート指定あり
        assert!(Encoder::new(encoder_config(Some(128_000))).is_ok());

        // ビットレート指定なし（バックエンドデフォルト）
        assert!(Encoder::new(encoder_config(None)).is_ok());

        // 無効なビットレート
        assert!(Encoder::new(encoder_config(Some(1_000))).is_err());
    }

    #[test]
    fn encode_silent() {
        let mut encoder =
            Encoder::new(encoder_config(Some(128_000))).expect("create encoder error");
        let mut sample_count = 0;

        for _ in 0..100 {
            encoder
                .encode(&[0; 100 * TEST_CHANNELS as usize])
                .expect("encode error");
            while let Some(encoded) = encoder.next_frame() {
                sample_count += encoded.samples;
            }
        }
        encoder.finish().expect("finish error");
        while let Some(encoded) = encoder.next_frame() {
            sample_count += encoded.samples;
        }

        assert_eq!(sample_count, 100 * 100);
    }

    #[test]
    fn decode_aac_silent() {
        // 有効な AAC データを取得するためにエンコーダーを使用する
        let mut encoder =
            Encoder::new(encoder_config(Some(128_000))).expect("create encoder error");
        let mut decoder = Decoder::new(DecoderConfig {
            codec: DecoderCodec::AacLc,
            input_sample_rate: TEST_SAMPLE_RATE,
            input_channels: TEST_CHANNELS,
        })
        .expect("create decoder error");

        // 無音のオーディオをエンコードする（パケット単位でリスト化する）
        let mut packets: Vec<Vec<u8>> = Vec::new();
        encoder
            .encode(&[0; 1024 * TEST_CHANNELS as usize])
            .expect("encode error");
        while let Some(encoded) = encoder.next_frame() {
            packets.push(encoded.data);
        }
        encoder.finish().expect("finish error");
        while let Some(encoded) = encoder.next_frame() {
            packets.push(encoded.data);
        }

        // 1 パケットずつ decode → next_frame（連結して 1 回の decode に渡さない）
        let mut total_decoded = Vec::new();
        for packet in packets {
            decoder.decode(&packet).expect("decode error");
            while let Some(data) = decoder.next_frame().expect("decode error") {
                total_decoded.extend(data);
            }
        }
        decoder.finish().expect("finish error");
        while let Some(data) = decoder.next_frame().expect("decode error") {
            total_decoded.extend(data);
        }

        // デコード結果を確認する
        // 出力にはエンコーダーのプライミングサンプルが含まれるため、入力の 1024 フレーム以上になりうる
        assert!(total_decoded.len() >= 1024 * TEST_CHANNELS as usize);
        assert!(total_decoded.iter().all(|v| *v == 0));
    }

    #[test]
    fn init_decoder_mp3() {
        let result = Decoder::new(DecoderConfig {
            codec: DecoderCodec::Mp3,
            input_sample_rate: 44100,
            input_channels: 2,
        });
        assert!(result.is_ok());
    }

    #[test]
    fn init_decoder_opus() {
        let result = Decoder::new(DecoderConfig {
            codec: DecoderCodec::Opus,
            input_sample_rate: 48000,
            input_channels: 2,
        });
        assert!(result.is_ok());
    }

    #[test]
    fn test_supported_codecs() {
        let codecs = supported_codecs();

        // `EncoderCodec` / `DecoderCodec` に対応する 3 種のみ
        assert_eq!(codecs.len(), 3);

        // AAC-LC はエンコード・デコード両方サポートされている
        let aac_lc = codecs
            .iter()
            .find(|c| c.codec == AudioCodecType::AacLc)
            .unwrap();
        assert!(aac_lc.decoding.supported);
        assert!(aac_lc.encoding.supported);
        // AAC-LC はビットレート制御モードが少なくとも 1 つある
        assert!(!aac_lc.encoding.bitrate_control_modes.is_empty());

        // MP3 はデコードのみサポートされている
        let mp3 = codecs
            .iter()
            .find(|c| c.codec == AudioCodecType::Mp3)
            .unwrap();
        assert!(mp3.decoding.supported);
        assert!(!mp3.encoding.supported);

        // Opus はデコードは可能（エンコード可否は OS により異なるためここでは検証しない）
        let opus = codecs
            .iter()
            .find(|c| c.codec == AudioCodecType::Opus)
            .unwrap();
        assert!(opus.decoding.supported);
    }

    /// コールバックへ渡す入力バッファを作る。
    fn input_buffer_list(data: *mut std::ffi::c_void, capacity: u32) -> sys::AudioBufferList {
        let mut list = super::audio_buffer_list_placeholder();
        list.mNumberBuffers = 1;
        list.mBuffers[0].mNumberChannels = TEST_CHANNELS as sys::UInt32;
        list.mBuffers[0].mData = data;
        list.mBuffers[0].mDataByteSize = capacity;
        list
    }

    /// 容量不足のとき、変換器のバッファへ書き込まず scratch_buf へコピーする。
    #[test]
    fn encoder_callback_uses_scratch_when_converter_buffer_is_too_small() {
        let mut encoder =
            Encoder::new(encoder_config(Some(128_000))).expect("エンコーダーを作れること");
        // 2 フレーム * 2ch。要求 2 パケットだと書き込み量は 8 バイト
        let pcm = [1i16, 2, 3, 4];
        let packets_requested = 2u32;
        let write_size = packets_requested * TEST_CHANNELS as u32 * size_of::<i16>() as u32;

        for capacity in [0, write_size - 1] {
            encoder.pcm_buf = pcm.to_vec();
            encoder.scratch_buf.clear();
            let mut converter_buf = [0xABu8; 8];
            let mut packets = packets_requested;
            let mut list = input_buffer_list(converter_buf.as_mut_ptr().cast(), capacity);
            let status = unsafe {
                Encoder::callback(
                    std::ptr::null_mut(),
                    &mut packets,
                    &mut list,
                    std::ptr::null_mut(),
                    (&mut encoder as *mut Encoder).cast(),
                )
            };
            assert_eq!(
                status,
                sys::noErr as i32,
                "容量 {capacity} でもコールバックは成功すること"
            );
            assert_eq!(
                converter_buf, [0xABu8; 8],
                "容量 {capacity} の変換器バッファへ書き込まないこと"
            );
            assert_eq!(
                encoder.scratch_buf, pcm,
                "容量 {capacity} では PCM を scratch_buf へコピーすること"
            );
            assert_eq!(
                list.mBuffers[0].mData,
                encoder.scratch_buf.as_mut_ptr().cast(),
                "容量 {capacity} では scratch_buf を入力として渡すこと"
            );
            assert_eq!(list.mBuffers[0].mDataByteSize, write_size);
            assert!(
                encoder.pcm_buf.is_empty(),
                "提供した PCM はバッファから取り除くこと"
            );
        }
    }

    /// finish 後の encode は入力を捨てずエラーにする。
    #[test]
    fn encode_after_finish_returns_error_without_changing_pcm() {
        let mut encoder =
            Encoder::new(encoder_config(Some(128_000))).expect("エンコーダーを作れること");
        encoder
            .encode(&[0; 1024 * TEST_CHANNELS as usize])
            .expect("finish 前の encode は成功すること");
        encoder.finish().expect("finish は成功すること");
        while encoder.next_frame().is_some() {}
        let before = encoder.pcm_buf.clone();
        let error = encoder
            .encode(&[1, 2, 3, 4])
            .expect_err("finish 後の encode はエラーになること");
        assert!(
            error.to_string().contains("Encoder::encode(finished)"),
            "エラーは finish 後の encode であることを示すこと: {error}"
        );
        assert_eq!(
            encoder.pcm_buf, before,
            "finish 後の encode は PCM バッファを変更しないこと"
        );
        assert!(
            encoder.next_frame().is_none(),
            "finish 後の encode はフレームを増やさないこと"
        );
    }

    /// 要求 0 パケットでは入力を提供済みにしない。
    #[test]
    fn decoder_callback_zero_packet_request_does_not_provide_input() {
        let mut decoder = Decoder::new(DecoderConfig {
            codec: DecoderCodec::AacLc,
            input_sample_rate: TEST_SAMPLE_RATE,
            input_channels: TEST_CHANNELS,
        })
        .expect("デコーダーを作れること");
        decoder.encoded_buf = b"packet".to_vec();
        decoder.packet_provided_in_this_fill = false;

        let mut sentinel = [0xABu8; 4];
        let sentinel_ptr = sentinel.as_mut_ptr().cast();
        let mut packets = 0u32;
        let mut list = input_buffer_list(sentinel_ptr, 99);
        let mut description: *mut sys::AudioStreamPacketDescription = std::ptr::null_mut();
        let status = unsafe {
            Decoder::callback(
                std::ptr::null_mut(),
                &mut packets,
                &mut list,
                &mut description,
                (&mut decoder as *mut Decoder).cast(),
            )
        };
        assert_eq!(
            status,
            sys::noErr as i32,
            "要求 0 パケットは成功として返すこと"
        );
        assert_eq!(packets, 0, "提供するパケット数は 0 のままであること");
        assert_eq!(
            list.mBuffers[0].mData, sentinel_ptr,
            "入力バッファのポインタを変えないこと"
        );
        assert_eq!(
            list.mBuffers[0].mDataByteSize, 99,
            "入力バッファのサイズを変えないこと"
        );
        assert_eq!(sentinel, [0xABu8; 4], "入力バッファの中身を変えないこと");
        assert!(description.is_null(), "パケット記述を設定しないこと");
        assert!(
            !decoder.packet_provided_in_this_fill,
            "提供済みフラグを立てないこと"
        );
        assert_eq!(decoder.encoded_buf, b"packet", "入力パケットを捨てないこと");
    }

    /// f32 のモノラルとステレオで、デコード結果のチャンネル数が入力と一致する。
    #[test]
    fn f32_roundtrip_keeps_channel_count() {
        for channels in [1u8, 2] {
            let mut encoder = Encoder::new_f32(EncoderConfig {
                codec: EncoderCodec::AacLc,
                sample_rate: TEST_SAMPLE_RATE,
                channels,
                bitrate: Some(128_000),
                bitrate_control_mode: None,
                codec_quality: None,
                vbr_quality: None,
            })
            .expect("f32 エンコーダーを作れること");
            let input_frames = 2048;
            let mut pcm = Vec::new();
            for frame in 0..input_frames {
                let sample = (2.0 * std::f32::consts::PI * 440.0 * frame as f32
                    / TEST_SAMPLE_RATE as f32)
                    .sin()
                    * 0.5;
                for channel in 0..channels {
                    let scale = if channel == 0 { 1.0 } else { 0.25 };
                    pcm.push(sample * scale);
                }
            }
            encoder
                .encode_f32(&pcm)
                .expect("f32 をエンコードできること");
            encoder
                .finish()
                .expect("エンコーダーの finish ができること");
            let mut packets = Vec::new();
            while let Some(frame) = encoder.next_frame() {
                packets.push(frame.data);
            }
            assert!(
                !packets.is_empty(),
                "{channels}ch のエンコードでパケットが出ること"
            );

            let config = DecoderConfig {
                codec: DecoderCodec::AacLc,
                input_sample_rate: TEST_SAMPLE_RATE,
                input_channels: channels,
            };
            let mut decoder =
                Decoder::new_f32(config.clone(), channels).expect("f32 デコーダーを作れること");
            let mut decoded_len = 0usize;
            for packet in &packets {
                decoder.decode(packet).expect("パケットを渡せること");
                while let Some(frame) = decoder.next_frame_f32().expect("デコードできること")
                {
                    assert_eq!(
                        frame.len() % channels as usize,
                        0,
                        "1 回の出力はチャンネル数の倍数であること"
                    );
                    decoded_len += frame.len();
                }
            }
            decoder.finish().expect("デコーダーの finish ができること");
            while let Some(frame) = decoder
                .next_frame_f32()
                .expect("finish 後もデコードできること")
            {
                assert_eq!(frame.len() % channels as usize, 0);
                decoded_len += frame.len();
            }
            assert!(decoded_len > 0, "{channels}ch のデコード結果があること");
            assert_eq!(
                decoded_len % channels as usize,
                0,
                "全体のサンプル数はチャンネル数の倍数であること"
            );

            // 同じパケットを 2 倍のチャンネル数で出すと、フレーム数が同じならサンプル数は 2 倍になる。
            // 出力チャンネル数の指定が無視されて常にステレオなら、この比にならない。
            if channels == 1 {
                let mut stereo =
                    Decoder::new_f32(config, 2).expect("2ch の f32 デコーダーを作れること");
                let mut stereo_len = 0usize;
                for packet in &packets {
                    stereo
                        .decode(packet)
                        .expect("2ch デコーダーへパケットを渡せること");
                    while let Some(frame) =
                        stereo.next_frame_f32().expect("2ch でデコードできること")
                    {
                        stereo_len += frame.len();
                    }
                }
                stereo
                    .finish()
                    .expect("2ch デコーダーの finish ができること");
                while let Some(frame) = stereo
                    .next_frame_f32()
                    .expect("2ch の finish 後もデコードできること")
                {
                    stereo_len += frame.len();
                }
                assert_eq!(
                    stereo_len,
                    decoded_len * 2,
                    "モノラルのパケットを 2ch でデコードするとサンプル数が 2 倍であること"
                );
            }
        }
    }
}
