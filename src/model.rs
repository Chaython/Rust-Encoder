use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Preset {
    H264,
    H265,
    H266,
    Av1,
    Vp8,
    Vp9,
    ProRes,
    Dnxhd,
    Dnxhr,
    CineForm,
    Hap,
    QtAnimation,
    Uncompressed,
    Mpeg1,
    Mpeg2,
    Mjpeg,
    Theora,
    Wmv,
    Xvid,
    Dv,
    Ffv1,
    AvcIntra,
    XdcamHd422,
    XdcamHd35,
    Bluray,
    Dvd,
    Xavc,
    XavcLongGop,
    Rewrap,
    Cut,
    Conform,
    ReplaceAudio,
    RemuxMkv,
    Wav,
    Aiff,
    Flac,
    Alac,
    Mp3,
    Aac,
    Ac3,
    Opus,
    Vorbis,
    Eac3,
    TrueHd,
    RemuxMp4,
    VideoOnly,
    PngStill,
    JpegStill,
    ExtractSrt,
    ExtractAss,
    FrameMd5,
    BlackDetect,
    FreezeDetect,
    SilenceDetect,
    LoudnessReport,
    SplitAudio,
    ExtractAttachments,
    RemuxMov,
    PngSequence,
    JpegSequence,
    TiffSequence,
}

/// Audio encoder chosen for video/rewrap outputs, or the codec used by the
/// dedicated Shutter audio functions. `Auto` keeps the preset-specific
/// default (AAC for most video codecs, Opus for VP9/VP8, PCM for ProRes/DNx).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioCodec {
    #[default]
    Auto,
    Copy,
    None,
    Pcm16,
    Pcm24,
    Pcm32,
    Pcm32Float,
    Flac,
    Aac,
    Mp3,
    Ac3,
    Opus,
    Vorbis,
    Eac3,
    TrueHd,
    Wma,
    Mp2,
}

impl AudioCodec {
    pub const ALL: [Self; 17] = [
        Self::Auto, Self::Copy, Self::None,
        Self::Pcm16, Self::Pcm24, Self::Pcm32, Self::Pcm32Float,
        Self::Flac, Self::Aac, Self::Mp3, Self::Ac3, Self::Opus,
        Self::Vorbis, Self::Eac3, Self::TrueHd, Self::Wma, Self::Mp2,
    ];
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Auto => "Auto (codec default)",
            Self::Copy => "Copy source audio",
            Self::None => "No audio",
            Self::Pcm16 => "PCM 16-bit",
            Self::Pcm24 => "PCM 24-bit",
            Self::Pcm32 => "PCM 32-bit",
            Self::Pcm32Float => "PCM 32-bit float",
            Self::Flac => "FLAC",
            Self::Aac => "AAC",
            Self::Mp3 => "MP3",
            Self::Ac3 => "AC3",
            Self::Opus => "Opus",
            Self::Vorbis => "Vorbis",
            Self::Eac3 => "Dolby Digital Plus (EAC3)",
            Self::TrueHd => "Dolby TrueHD",
            Self::Wma => "WMA",
            Self::Mp2 => "MP2",
        }
    }
    /// FFmpeg encoder name for the explicit audio codecs. `None` covers the
    /// non-encoder variants: `Auto` keeps the preset-specific default, while
    /// `Copy`/`None` change muxing instead of selecting an encoder.
    /// Every mapping below was verified against the bundled FFmpeg build.
    pub const fn ffmpeg_encoder(self) -> Option<&'static str> {
        match self {
            Self::Pcm16 => Some("pcm_s16le"),
            Self::Pcm24 => Some("pcm_s24le"),
            Self::Pcm32 => Some("pcm_s32le"),
            Self::Pcm32Float => Some("pcm_f32le"),
            Self::Flac => Some("flac"),
            Self::Aac => Some("aac"),
            Self::Mp3 => Some("libmp3lame"),
            Self::Ac3 => Some("ac3"),
            Self::Opus => Some("libopus"),
            Self::Vorbis => Some("libvorbis"),
            Self::Eac3 => Some("eac3"),
            Self::TrueHd => Some("truehd"),
            Self::Wma => Some("wmav2"),
            Self::Mp2 => Some("mp2"),
            Self::Auto | Self::Copy | Self::None => None,
        }
    }
    /// Lossy encoders need an explicit target bitrate (`-b:a`).
    pub const fn is_lossy(self) -> bool {
        matches!(self, Self::Aac | Self::Mp3 | Self::Ac3 | Self::Opus
            | Self::Vorbis | Self::Eac3 | Self::Wma | Self::Mp2)
    }
}

impl Preset {
    pub const ALL: [Preset; 61] = [
        Self::H264, Self::H265, Self::H266, Self::Av1, Self::Vp8, Self::Vp9,
        Self::ProRes, Self::Dnxhd, Self::Dnxhr, Self::CineForm, Self::Hap,
        Self::QtAnimation, Self::Uncompressed, Self::Mpeg1, Self::Mpeg2,
        Self::Mjpeg, Self::Theora, Self::Wmv, Self::Xvid, Self::Dv, Self::Ffv1,
        Self::AvcIntra, Self::XdcamHd422, Self::XdcamHd35, Self::Bluray,
        Self::Dvd, Self::Xavc, Self::XavcLongGop,
        Self::Rewrap, Self::Cut, Self::Conform, Self::ReplaceAudio,
        Self::RemuxMkv, Self::RemuxMp4, Self::RemuxMov, Self::VideoOnly,
        Self::Wav, Self::Aiff, Self::Flac, Self::Alac, Self::Mp3, Self::Aac,
        Self::Ac3, Self::Opus, Self::Vorbis, Self::Eac3, Self::TrueHd,
        Self::PngStill, Self::JpegStill, Self::ExtractSrt, Self::ExtractAss,
        Self::FrameMd5, Self::BlackDetect, Self::FreezeDetect,
        Self::SilenceDetect, Self::LoudnessReport, Self::SplitAudio,
        Self::ExtractAttachments, Self::PngSequence, Self::JpegSequence,
        Self::TiffSequence,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264 / MP4", Self::H265 => "H.265 / MP4",
            Self::H266 => "H.266 / MP4", Self::Av1 => "AV1 / MKV",
            Self::Vp8 => "VP8 / WebM", Self::Vp9 => "VP9 / WebM",
            Self::ProRes => "Apple ProRes / MOV", Self::Dnxhd => "DNxHD / MOV",
            Self::Dnxhr => "DNxHR / MOV", Self::CineForm => "GoPro CineForm / MOV",
            Self::Hap => "HAP / MOV", Self::QtAnimation => "QT Animation / MOV",
            Self::Uncompressed => "Uncompressed / MOV", Self::Mpeg1 => "MPEG-1 / MPG",
            Self::Mpeg2 => "MPEG-2 / MPG", Self::Mjpeg => "MJPEG / MOV",
            Self::Theora => "Theora / OGV", Self::Wmv => "WMV / WMV",
            Self::Xvid => "Xvid / AVI", Self::Dv => "DV / MOV",
            Self::Ffv1 => "FFV1 / MKV", Self::AvcIntra => "AVC-Intra 100 / MXF",
            Self::XdcamHd422 => "XDCAM HD422 / MXF",
            Self::XdcamHd35 => "XDCAM HD 35 / MXF", Self::Bluray => "Blu-ray / MKV",
            Self::Dvd => "DVD / MPG", Self::Xavc => "XAVC / MXF",
            Self::XavcLongGop => "XAVC Long GOP / MXF",
            Self::Rewrap => "Rewrap / change container (stream copy)",
            Self::Cut => "Cut without re-encoding (stream copy)",
            Self::Conform => "Conform speed / FPS (stream copy)",
            Self::ReplaceAudio => "Replace audio / stream copy video",
            Self::RemuxMkv => "Rewrap / MKV (stream copy)",
            Self::RemuxMp4 => "Rewrap / MP4 (stream copy)",
            Self::RemuxMov => "Rewrap / MOV (A/V copy)",
            Self::PngSequence => "Export image sequence / PNG",
            Self::JpegSequence => "Export image sequence / JPEG",
            Self::TiffSequence => "Export image sequence / TIFF",
            Self::VideoOnly => "Extract video / MKV (stream copy)",
            Self::PngStill => "Extract still frame / PNG",
            Self::JpegStill => "Extract still frame / JPEG",
            Self::ExtractSrt => "Extract subtitles / SRT",
            Self::ExtractAss => "Extract subtitles / ASS",
            Self::FrameMd5 => "Frame checksum / MD5",
            Self::BlackDetect => "Detect black frames / TXT",
            Self::FreezeDetect => "Detect frozen video / TXT",
            Self::SilenceDetect => "Detect silent audio / TXT",
            Self::LoudnessReport => "Measure EBU R128 loudness / TXT",
            Self::SplitAudio => "Split audio / per-channel WAV",
            Self::ExtractAttachments => "Extract attachments / folder",
            Self::Wav => "Audio / WAV", Self::Aiff => "Audio / AIFF",
            Self::Flac => "Audio / FLAC", Self::Alac => "Audio / ALAC (M4A)",
            Self::Mp3 => "Audio / MP3", Self::Aac => "Audio / AAC (M4A)",
            Self::Ac3 => "Audio / AC3", Self::Opus => "Audio / Opus",
            Self::Vorbis => "Audio / Vorbis (OGA)",
            Self::Eac3 => "Audio / Dolby Digital Plus (EAC3)",
            Self::TrueHd => "Audio / Dolby TrueHD (THD)",
        }
    }
    pub const fn extension(self) -> &'static str {
        match self {
            Self::H264 | Self::H265 | Self::H266 => "mp4",
            Self::Av1 | Self::Ffv1 | Self::Bluray | Self::RemuxMkv => "mkv",
            Self::Vp8 | Self::Vp9 => "webm",
            Self::ProRes | Self::Dnxhd | Self::Dnxhr | Self::CineForm | Self::Hap
                | Self::QtAnimation | Self::Uncompressed | Self::Mjpeg | Self::Dv => "mov",
            Self::Mpeg1 | Self::Mpeg2 | Self::Dvd => "mpg",
            Self::Theora => "ogv", Self::Wmv => "wmv", Self::Xvid => "avi",
            Self::AvcIntra | Self::XdcamHd422 | Self::XdcamHd35
                | Self::Xavc | Self::XavcLongGop => "mxf",
            // Dynamic-extension presets fall back to MKV; output_path keeps
            // the source container when no explicit container is selected.
            Self::Rewrap | Self::Conform | Self::ReplaceAudio | Self::Cut => "mkv",
            Self::RemuxMp4 => "mp4", Self::RemuxMov => "mov", Self::VideoOnly => "mkv",
            Self::PngStill => "png", Self::JpegStill => "jpg",
            Self::PngSequence => "png", Self::JpegSequence => "jpg",
            Self::TiffSequence => "tif",
            Self::ExtractSrt => "srt", Self::ExtractAss => "ass", Self::FrameMd5 => "md5",
            Self::BlackDetect | Self::FreezeDetect | Self::SilenceDetect | Self::LoudnessReport => "txt",
            Self::Wav | Self::SplitAudio => "wav", Self::Aiff => "aif", Self::Flac => "flac",
            Self::Alac | Self::Aac => "m4a", Self::Mp3 => "mp3",
            Self::Ac3 => "ac3", Self::Opus => "opus", Self::Vorbis => "oga",
            Self::Eac3 => "eac3", Self::TrueHd => "thd",
            // The attachment extractor writes loose files into a folder, not
            // a single named output; this only satisfies naming invariants.
            Self::ExtractAttachments => "attachments",
        }
    }
    pub const fn video(self) -> bool {
        matches!(self, Self::H264 | Self::H265 | Self::H266 | Self::Av1 | Self::Vp8
            | Self::Vp9 | Self::ProRes | Self::Dnxhd | Self::Dnxhr | Self::CineForm
            | Self::Hap | Self::QtAnimation | Self::Uncompressed | Self::Mpeg1
            | Self::Mpeg2 | Self::Mjpeg | Self::Theora | Self::Wmv | Self::Xvid
            | Self::Dv | Self::Ffv1 | Self::AvcIntra | Self::XdcamHd422
            | Self::XdcamHd35 | Self::Bluray | Self::Dvd | Self::Xavc | Self::XavcLongGop
            // Image sequences ride the video pipeline so the whole filter
            // chain (crop, scale, frame rate, watermark) applies to frames.
            | Self::PngSequence | Self::JpegSequence | Self::TiffSequence)
    }
    /// Functions that are video codecs with encoder rate control controls
    /// (target bitrate / CQ / CRF). Fixed-format professional codecs are
    /// intentionally excluded.
    pub const fn is_rate_controlled_video(self) -> bool {
        matches!(self, Self::H264 | Self::H265 | Self::H266 | Self::Av1
            | Self::Vp8 | Self::Vp9 | Self::Mpeg1 | Self::Mpeg2 | Self::Mjpeg
            | Self::Theora | Self::Wmv | Self::Xvid)
    }
    pub const fn report(self) -> bool {
        matches!(self, Self::BlackDetect | Self::FreezeDetect | Self::SilenceDetect | Self::LoudnessReport)
    }
    pub const fn audio_only(self) -> bool {
        matches!(self, Self::Wav | Self::Aiff | Self::Flac | Self::Alac | Self::Mp3
            | Self::Aac | Self::Ac3 | Self::Opus | Self::Vorbis | Self::Eac3
            | Self::TrueHd | Self::SplitAudio)
    }
    /// Stream-copy container rewraps and simple wrapper functions.
    pub const fn stream_copy(self) -> bool {
        matches!(self, Self::RemuxMkv | Self::RemuxMp4 | Self::RemuxMov
            | Self::VideoOnly | Self::Rewrap | Self::Conform | Self::ReplaceAudio
            | Self::Cut)
    }
    /// Whether the output container can be overridden by the user.
    pub const fn allows_container_override(self) -> bool {
        self.video() || matches!(self, Self::Rewrap | Self::Conform | Self::ReplaceAudio
            | Self::RemuxMkv | Self::RemuxMp4 | Self::RemuxMov | Self::VideoOnly
            | Self::Cut)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareEncoder {
    #[default]
    Software,
    Nvenc,
    Qsv,
    Amf,
    VideoToolbox,
}

impl HardwareEncoder {
    pub const ALL: [Self; 5] = [Self::Software, Self::Nvenc, Self::Qsv, Self::Amf, Self::VideoToolbox];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Software => "CPU / Software",
            Self::Nvenc => "NVIDIA NVENC",
            Self::Qsv => "Intel Quick Sync",
            Self::Amf => "AMD AMF",
            Self::VideoToolbox => "Apple VideoToolbox",
        }
    }
    pub const fn codec(self, preset: Preset) -> Option<&'static str> {
        match (self, preset) {
            (Self::Nvenc, Preset::H264) => Some("h264_nvenc"),
            (Self::Nvenc, Preset::H265) => Some("hevc_nvenc"),
            (Self::Qsv, Preset::H264) => Some("h264_qsv"),
            (Self::Qsv, Preset::H265) => Some("hevc_qsv"),
            (Self::Amf, Preset::H264) => Some("h264_amf"),
            (Self::Amf, Preset::H265) => Some("hevc_amf"),
            (Self::VideoToolbox, Preset::H264) => Some("h264_videotoolbox"),
            (Self::VideoToolbox, Preset::H265) => Some("hevc_videotoolbox"),
            _ => None,
        }
    }
}

/// GPU decode/filter acceleration backend. `Auto` means no explicit
/// `-hwaccel`; FFmpeg decodes in software. A non-`Auto` choice inserts
/// `-hwaccel <name>` before the primary input, and when both decoding and
/// filtering opt in, `-hwaccel_output_format <name>` keeps frames in GPU
/// memory through the filter chain (zero-copy).
///
/// The UI gates each backend on the background hardware scan: CUDA is
/// offered only when NVENC passed a real one-frame encode test, QSV only
/// when Quick Sync passed, and so on. A scan pass proves the backend works
/// with the installed driver, so the combos never advertise what the
/// machine cannot use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuAccel {
    #[default]
    Auto,
    Cuda,
    Qsv,
    Amf,
    VideoToolbox,
}

impl GpuAccel {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Cuda, Self::Qsv, Self::Amf, Self::VideoToolbox];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Cuda => "NVIDIA CUDA",
            Self::Qsv => "Intel Quick Sync",
            Self::Amf => "AMD AMF",
            Self::VideoToolbox => "Apple VideoToolbox",
        }
    }
    /// FFmpeg `-hwaccel` / `-hwaccel_output_format` value. `None` for `Auto`.
    pub const fn hwaccel_name(self) -> Option<&'static str> {
        match self {
            Self::Cuda => Some("cuda"),
            Self::Qsv => Some("qsv"),
            Self::Amf => Some("d3d11va"),
            Self::VideoToolbox => Some("videotoolbox"),
            Self::Auto => None,
        }
    }
    /// FFmpeg `-hwaccels` entries that satisfy this backend, for gating the
    /// decode/filter combos on the FFmpeg-verified decoder report.
    pub const fn hwaccel_names(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Cuda => Some(&["cuda"]),
            Self::Qsv => Some(&["qsv"]),
            Self::Amf => Some(&["d3d11va", "d3d12va", "amf"]),
            Self::VideoToolbox => Some(&["videotoolbox"]),
            Self::Auto => None,
        }
    }
    pub const fn gate_encoder(self) -> Option<HardwareEncoder> {
        match self {
            Self::Cuda => Some(HardwareEncoder::Nvenc),
            Self::Qsv => Some(HardwareEncoder::Qsv),
            Self::Amf => Some(HardwareEncoder::Amf),
            Self::VideoToolbox => Some(HardwareEncoder::VideoToolbox),
            Self::Auto => None,
        }
    }
}

/// Stream metadata only: changing the tag does NOT change source color or
/// perform HDR/SDR tone mapping. Use only on correctly graded source material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorSignal {
    #[default]
    Automatic,
    Bt709,
    Bt2020Pq,
    Bt2020Hlg,
}

impl ColorSignal {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Auto / source",
            Self::Bt709 => "Rec.709 SDR metadata",
            Self::Bt2020Pq => "BT.2020 / PQ HDR10 metadata",
            Self::Bt2020Hlg => "BT.2020 / HLG metadata",
        }
    }

    pub const fn ffmpeg_values(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::Automatic => None,
            Self::Bt709 => Some(("bt709", "bt709", "bt709")),
            Self::Bt2020Pq => Some(("bt2020", "smpte2084", "bt2020nc")),
            Self::Bt2020Hlg => Some(("bt2020", "arib-std-b67", "bt2020nc")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub preset: Preset,
    pub quality: u8,
    pub output_bit_depth: u8, // 0 encoder default, 8 or 10
    pub color_signal: ColorSignal,
    pub use_video_bitrate: bool,
    pub two_pass: bool,
    pub video_bitrate_kbps: u32,
    pub max_video_bitrate_kbps: u32, // 0 = no maximum
    pub encoder_speed: u8, // 0 faster, 1 balanced, 2 better compression
    pub encoder_threads: u8, // 0 = automatic
    pub keyframe_interval: u16, // 0 = automatic
    pub faststart: bool,
    pub target_width: u32,
    pub audio_bitrate_kbps: u16,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub normalize_audio: bool,
    #[serde(default = "default_normalization_target_lufs")]
    pub normalization_target_lufs: i8,
    #[serde(default)]
    pub audio_fade_in_seconds: f32,
    #[serde(default)]
    pub video_fade_in_seconds: f32,
    #[serde(default)]
    pub audio_fade_out_seconds: f32,
    #[serde(default)]
    pub video_fade_out_seconds: f32,
    pub hardware_encoder: HardwareEncoder,
    pub gpu_decoding: GpuAccel,
    pub gpu_filtering: GpuAccel,
    pub frame_rate: u16, // 0 keeps the source frame rate
    #[serde(default)]
    pub frame_rate_numerator: u32, // 0 uses integer FPS; otherwise rational FPS
    #[serde(default = "default_fps_denominator")]
    pub frame_rate_denominator: u32,
    pub crop_width: u32, // 0 disables crop
    pub crop_height: u32,
    pub crop_x: u32,
    pub crop_y: u32,
    pub rotate_degrees: u16, // 0/90/180/270
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    pub audio_stream: i32, // -1 all, -2 none, otherwise zero-based track index
    #[serde(default = "default_audio_mix_secondary_stream")]
    pub audio_mix_secondary_stream: i32, // -1 disables mix; >=0 selects secondary
    #[serde(default)]
    pub audio_mix_extra_tracks: Vec<u8>, // optional additional selected audio tracks, up to 6
    pub subtitle_stream: i32, // -1 none, otherwise zero-based track index
    pub video_stream: u32, // zero-based track index
    pub deinterlace: bool,
    #[serde(default)]
    pub broadcast_video_limiter: bool,
    #[serde(default)]
    pub video_detail_amount: i8, // Shutter detail slider -10..10 (smartblur)
    #[serde(default)]
    pub video_grain_amount: u8, // Shutter grain slider 0..100
    #[serde(default)]
    pub video_nlmeans_strength: u8, // Shutter NLMeans strength 0..10
    #[serde(default)]
    pub video_deflicker_amount: u8, // Shutter exposure smoothing 0..100
    pub denoise: bool,
    pub sharpen: bool,
    pub brightness: f32, // -1.0..1.0
    pub contrast: f32,   // 0.0..2.0
    pub saturation: f32, // 0.0..3.0
    pub gamma: f32,      // 0.1..4.0
    pub audio_channels: u8, // 0 source, 1 mono, 2 stereo
    pub audio_sample_rate: u32, // 0 original
    pub audio_gain_db: f32, // -30..30 dB
    #[serde(default)]
    pub audio_offset_seconds: f32, // positive delays audio; negative advances it
    #[serde(default)]
    pub audio_highpass_hz: u32, // 0 disables
    #[serde(default)]
    pub audio_lowpass_hz: u32, // 0 disables
    #[serde(default)]
    pub audio_equalizer_db: f32, // peaking equalizer gain, 0 disables
    #[serde(default = "default_audio_equalizer_hz")]
    pub audio_equalizer_hz: u32, // center frequency
    #[serde(default)]
    pub audio_eq_bands_db: [f32; 5], // 100, 300, 1000, 3000, 10000 Hz
    #[serde(default)]
    pub two_pass_audio: bool, // accurate measured loudnorm
    #[serde(default)]
    pub audio_replacement_path: String, // external audio file replaces source audio
    #[serde(default)]
    pub audio_swap_stereo: bool,
    #[serde(default = "default_audio_channel_gains")]
    pub audio_channel_gains: [f32; 8], // per-source-channel linear gains
    #[serde(default)]
    pub subtitle_burn_in: bool,
    #[serde(default)]
    pub subtitle_burn_font_size: u8, // 0 = renderer default; 8–72
    #[serde(default)]
    pub subtitle_burn_margin: u16, // vertical margin; 0 = renderer default
    #[serde(default)]
    pub subtitle_burn_position_top: bool, // bottom by default
    #[serde(default)]
    pub external_subtitle_path: String, // external SRT/ASS/VTT
    #[serde(default)]
    pub subtitle_language: String, // ISO 639-2 tag for the muxed subtitle stream
    #[serde(default)]
    pub subtitle_title: String, // title tag for the muxed subtitle stream
    #[serde(default)]
    pub attachment_paths: Vec<String>, // files to attach on MKV rewrap
    #[serde(default)]
    pub lut_path: String, // .cube/.3dl LUT applied before grading
    #[serde(default)]
    pub hdr_to_sdr: bool, // tone map HDR (PQ/HLG) down to SDR
    #[serde(default)]
    pub convert_color_space: u8, // 0 keep, 1 BT.709, 2 BT.2020 (SDR)
    #[serde(default)]
    pub hdr_mastering: bool, // emit mastering-display/CLL SEI for PQ output
    #[serde(default = "default_hdr_mastering_peak")]
    pub hdr_mastering_peak: u16, // display peak luminance in nits
    #[serde(default)]
    pub hdr_max_cll: u16, // MaxCLL nits; 0 unspecified
    #[serde(default)]
    pub hdr_max_fall: u16, // MaxFALL nits; 0 unspecified
    #[serde(default)]
    pub merge_clip_ranges: bool, // one merged export for all marked clips
    #[serde(default)]
    pub audio_track_language: String, // ISO 639 tag for the encoded audio stream
    #[serde(default)]
    pub audio_track_title: String, // title for the encoded audio stream
    #[serde(default)]
    pub video_track_title: String, // title for the encoded video stream
    #[serde(default)]
    pub frame_interpolation: bool, // motion-compensated interpolation to the target rate
    #[serde(default)]
    pub fps_mode: u8, // 0 auto, 1 constant (CFR), 2 variable passthrough (VFR)
    #[serde(default)]
    pub watermark_path: String, // PNG/JPG overlay image
    #[serde(default)]
    pub watermark_position: u8, // 0..8 grid, top-left..bottom-right
    #[serde(default = "default_watermark_scale")]
    pub watermark_scale_percent: u8, // mark width as % of output width
    #[serde(default = "default_watermark_opacity")]
    pub watermark_opacity: u8, // 1–100
    #[serde(default)]
    pub image_sequence_import: bool, // numbered frames become one video input
    #[serde(default)]
    pub watch_folder_enabled: bool,
    #[serde(default)]
    pub watch_folder_path: String,
    #[serde(default)]
    pub watch_folder_interval_secs: u16, // 0 -> 5 in the UI
    #[serde(default)]
    pub sequence_framerate: u16, // 0 = demuxer default (25)
    #[serde(default)]
    pub strip_metadata: bool, // drop metadata tags from image exports
    #[serde(default)]
    pub detection_threshold_db: f32, // 0 = preset default noise floor
    #[serde(default)]
    pub detection_min_duration: f32, // 0 = 0.5 s default event length
    #[serde(default)]
    pub black_pixel_threshold: u8, // 0 = 10 % black pixel share
    pub output_dir: String,
    pub ffmpeg_path: String,
    pub ffprobe_path: String,
    pub ffplay_path: String,
    #[serde(default)]
    pub ytdlp_path: String,
    pub dark_theme: bool,
    pub workspace_left_fraction: f32,
    pub workspace_right_fraction: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: Preset::H264, quality: 23,
            output_bit_depth: 0, color_signal: ColorSignal::Automatic,
            use_video_bitrate: false, two_pass: false, video_bitrate_kbps: 4000,
            max_video_bitrate_kbps: 0, encoder_speed: 1, encoder_threads: 0,
            keyframe_interval: 0, faststart: true, target_width: 0,
            audio_bitrate_kbps: 192, start_seconds: 0.0, end_seconds: 0.0,
            normalize_audio: false, normalization_target_lufs: -16, audio_fade_in_seconds: 0.0,
            video_fade_in_seconds: 0.0, audio_fade_out_seconds: 0.0, video_fade_out_seconds: 0.0,
            hardware_encoder: HardwareEncoder::Software, frame_rate: 0, frame_rate_numerator: 0, frame_rate_denominator: 1,
            gpu_decoding: GpuAccel::Auto, gpu_filtering: GpuAccel::Auto,
            crop_width: 0, crop_height: 0, crop_x: 0, crop_y: 0,
            rotate_degrees: 0, flip_horizontal: false, flip_vertical: false,
            audio_stream: -1, audio_mix_secondary_stream: -1, audio_mix_extra_tracks: Vec::new(), subtitle_stream: -1, video_stream: 0,
            deinterlace: false, broadcast_video_limiter: false, video_detail_amount: 0,
            video_grain_amount: 0, video_nlmeans_strength: 0,
            video_deflicker_amount: 0, denoise: false, sharpen: false,
            brightness: 0.0, contrast: 1.0, saturation: 1.0, gamma: 1.0,
            audio_channels: 0, audio_sample_rate: 0, audio_gain_db: 0.0, audio_offset_seconds: 0.0, audio_highpass_hz: 0, audio_lowpass_hz: 0, audio_equalizer_db: 0.0, audio_equalizer_hz: 1000, audio_eq_bands_db: [0.0; 5],
            two_pass_audio: false, audio_replacement_path: String::new(),
            audio_swap_stereo: false, audio_channel_gains: [1.0; 8],
            subtitle_burn_in: false, subtitle_burn_font_size: 0, subtitle_burn_margin: 0,
            subtitle_burn_position_top: false, external_subtitle_path: String::new(),
            subtitle_language: String::new(), subtitle_title: String::new(),
            attachment_paths: Vec::new(),
            lut_path: String::new(), hdr_to_sdr: false, convert_color_space: 0,
            hdr_mastering: false, hdr_mastering_peak: 1000, hdr_max_cll: 0, hdr_max_fall: 0,
            merge_clip_ranges: false,
            audio_track_language: String::new(), audio_track_title: String::new(),
            video_track_title: String::new(),
            frame_interpolation: false, fps_mode: 0, watermark_path: String::new(),
            watermark_position: 8, watermark_scale_percent: 20, watermark_opacity: 100,
            image_sequence_import: false, sequence_framerate: 0,
            strip_metadata: false,
            watch_folder_enabled: false, watch_folder_path: String::new(),
            watch_folder_interval_secs: 5,
            detection_threshold_db: 0.0, detection_min_duration: 0.0,
            black_pixel_threshold: 0,
            output_dir: String::new(),
            ffmpeg_path: String::new(), ffprobe_path: String::new(),
            ytdlp_path: String::new(),
            ffplay_path: String::new(), dark_theme: true,
            workspace_left_fraction: 0.21, workspace_right_fraction: 0.29,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EncodeOptions {
    pub preset: Preset,
    pub quality: u8,
    pub output_bit_depth: u8,
    pub color_signal: ColorSignal,
    pub use_video_bitrate: bool,
    pub two_pass: bool,
    pub video_bitrate_kbps: u32,
    pub max_video_bitrate_kbps: u32,
    pub encoder_speed: u8,
    pub encoder_threads: u8,
    pub keyframe_interval: u16,
    pub faststart: bool,
    pub target_width: u32,
    pub audio_bitrate_kbps: u16,
    /// Per-function audio encoder override for video/rewrap outputs.
    /// `Auto` keeps the preset's container-safe default; the options UI does
    /// not expose it yet, so queued jobs currently always carry `Auto`.
    #[serde(default)]
    pub audio_codec: AudioCodec,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub normalize_audio: bool,
    pub normalization_target_lufs: i8,
    pub audio_fade_in_seconds: f32,
    pub video_fade_in_seconds: f32,
    pub audio_fade_out_seconds: f32,
    pub video_fade_out_seconds: f32,
    pub hardware_encoder: HardwareEncoder,
    pub gpu_decoding: GpuAccel,
    pub gpu_filtering: GpuAccel,
    pub frame_rate: u16, // 0 keeps the source frame rate
    pub frame_rate_numerator: u32, // 0 uses integer FPS; otherwise rational FPS
    pub frame_rate_denominator: u32,
    pub crop_width: u32, // 0 disables crop
    pub crop_height: u32,
    pub crop_x: u32,
    pub crop_y: u32,
    pub rotate_degrees: u16, // 0/90/180/270
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    pub audio_stream: i32, // -1 all, -2 none, otherwise zero-based track index
    pub audio_mix_secondary_stream: i32, // -1 disables mixing
    pub audio_mix_extra_tracks: Vec<u8>, // additional selected tracks
    pub subtitle_stream: i32, // -1 none, otherwise zero-based track index
    pub video_stream: u32, // zero-based track index
    pub deinterlace: bool,
    pub broadcast_video_limiter: bool,
    pub video_detail_amount: i8, // Shutter detail slider -10..10 (smartblur)
    pub video_grain_amount: u8, // Shutter grain slider 0..100
    pub video_nlmeans_strength: u8, // Shutter NLMeans strength 0..10
    pub video_deflicker_amount: u8, // Shutter exposure smoothing 0..100
    pub denoise: bool,
    pub sharpen: bool,
    pub brightness: f32, // -1.0..1.0
    pub contrast: f32,   // 0.0..2.0
    pub saturation: f32, // 0.0..3.0
    pub gamma: f32,      // 0.1..4.0
    pub audio_channels: u8, // 0 source, 1 mono, 2 stereo
    pub audio_sample_rate: u32, // 0 original
    pub audio_gain_db: f32, // -30..30 dB
    pub audio_offset_seconds: f32, // positive delays audio; negative advances it
    pub audio_highpass_hz: u32, // 0 disables
    pub audio_lowpass_hz: u32, // 0 disables
    pub audio_equalizer_db: f32, // peaking equalizer gain, 0 disables
    pub audio_equalizer_hz: u32, // center frequency
    pub audio_eq_bands_db: [f32; 5], // 100, 300, 1000, 3000, 10000 Hz
    pub two_pass_audio: bool,
    pub audio_replacement: Option<PathBuf>,
    pub audio_swap_stereo: bool,
    pub audio_channel_gains: [f32; 8],
    /// Per-job: single channel extracted to mono (255 = off). Set by the
    /// queue when expanding a Split Audio function; not a saved preference.
    pub audio_channel_extract: u8,
    /// Per-job: probed channel count of the selected source audio stream.
    /// The pan remix builder refuses to guess when this is unknown (0).
    pub source_audio_channels: u8,
    pub subtitle_burn_in: bool,
    pub subtitle_burn_font_size: u8,
    pub subtitle_burn_margin: u16,
    pub subtitle_burn_position_top: bool,
    pub external_subtitle: Option<PathBuf>,
    pub subtitle_language: String,
    pub subtitle_title: String,
    pub attachment_paths: Vec<PathBuf>,
    pub lut: Option<PathBuf>,
    pub hdr_to_sdr: bool,
    pub convert_color_space: u8,
    pub hdr_mastering: bool,
    pub hdr_mastering_peak: u16,
    pub hdr_max_cll: u16,
    pub hdr_max_fall: u16,
    /// Per-job probed color tags of the selected video stream. Empty means
    /// unknown; color conversions then assume the mode's standard input.
    pub source_color_primaries: String,
    pub source_color_transfer: String,
    pub source_color_matrix: String,
    /// Per-job multi-cut export ranges (EDL). Empty means a plain export;
    /// the queue fills this when merging all marked clips into one output.
    pub cut_ranges: Vec<(f64, f64)>,
    pub audio_track_language: String,
    pub audio_track_title: String,
    pub video_track_title: String,
    pub frame_interpolation: bool,
    pub fps_mode: u8,
    pub watermark: Option<PathBuf>,
    pub watermark_position: u8,
    pub watermark_scale_percent: u8,
    pub watermark_opacity: u8,
    pub detection_threshold_db: f32,
    pub detection_min_duration: f32,
    pub black_pixel_threshold: u8,
    pub image_sequence_import: bool,
    pub sequence_framerate: u16,
    pub strip_metadata: bool,
    /// Per-job probed width of the selected video stream; sizes the
    /// watermark when the output keeps the source resolution.
    pub source_video_width: u32,
    pub output_dir: Option<PathBuf>,
    pub ffmpeg: PathBuf,
}

impl Settings {
    pub fn encode_options(&self) -> EncodeOptions {
        EncodeOptions {
            preset: self.preset,
            quality: self.quality, output_bit_depth: self.output_bit_depth,
            color_signal: self.color_signal, use_video_bitrate: self.use_video_bitrate,
            two_pass: self.two_pass,
            video_bitrate_kbps: self.video_bitrate_kbps,
            max_video_bitrate_kbps: self.max_video_bitrate_kbps,
            encoder_speed: self.encoder_speed, encoder_threads: self.encoder_threads,
            keyframe_interval: self.keyframe_interval, faststart: self.faststart,
            target_width: self.target_width,
            audio_bitrate_kbps: self.audio_bitrate_kbps,
            audio_codec: AudioCodec::Auto,
            start_seconds: self.start_seconds, end_seconds: self.end_seconds,
            normalize_audio: self.normalize_audio,
            normalization_target_lufs: self.normalization_target_lufs,
            audio_fade_in_seconds: self.audio_fade_in_seconds,
            video_fade_in_seconds: self.video_fade_in_seconds,
            audio_fade_out_seconds: self.audio_fade_out_seconds,
            video_fade_out_seconds: self.video_fade_out_seconds,
            hardware_encoder: self.hardware_encoder, frame_rate: self.frame_rate,
            gpu_decoding: self.gpu_decoding, gpu_filtering: self.gpu_filtering,
            frame_rate_numerator: self.frame_rate_numerator,
            frame_rate_denominator: self.frame_rate_denominator,
            crop_width: self.crop_width, crop_height: self.crop_height,
            crop_x: self.crop_x, crop_y: self.crop_y,
            rotate_degrees: self.rotate_degrees,
            flip_horizontal: self.flip_horizontal, flip_vertical: self.flip_vertical,
            audio_stream: self.audio_stream, audio_mix_secondary_stream: self.audio_mix_secondary_stream,
            audio_mix_extra_tracks: self.audio_mix_extra_tracks.clone(),
            subtitle_stream: self.subtitle_stream,
            video_stream: self.video_stream,
            deinterlace: self.deinterlace, broadcast_video_limiter: self.broadcast_video_limiter,
            video_detail_amount: self.video_detail_amount,
            video_grain_amount: self.video_grain_amount,
            video_nlmeans_strength: self.video_nlmeans_strength,
            video_deflicker_amount: self.video_deflicker_amount, denoise: self.denoise, sharpen: self.sharpen,
            brightness: self.brightness, contrast: self.contrast,
            saturation: self.saturation, gamma: self.gamma,
            audio_channels: self.audio_channels, audio_sample_rate: self.audio_sample_rate,
            audio_gain_db: self.audio_gain_db,
            audio_offset_seconds: self.audio_offset_seconds,
            audio_highpass_hz: self.audio_highpass_hz,
            audio_lowpass_hz: self.audio_lowpass_hz,
            audio_equalizer_db: self.audio_equalizer_db,
            audio_equalizer_hz: self.audio_equalizer_hz,
            audio_eq_bands_db: self.audio_eq_bands_db,
            two_pass_audio: self.two_pass_audio,
            audio_replacement: (!self.audio_replacement_path.trim().is_empty())
                .then(|| PathBuf::from(self.audio_replacement_path.trim())),
            audio_swap_stereo: self.audio_swap_stereo,
            audio_channel_gains: self.audio_channel_gains,
            audio_channel_extract: u8::MAX,
            source_audio_channels: 0,
            subtitle_burn_in: self.subtitle_burn_in,
            subtitle_burn_font_size: self.subtitle_burn_font_size,
            subtitle_burn_margin: self.subtitle_burn_margin,
            subtitle_burn_position_top: self.subtitle_burn_position_top,
            external_subtitle: (!self.external_subtitle_path.trim().is_empty())
                .then(|| PathBuf::from(self.external_subtitle_path.trim())),
            subtitle_language: self.subtitle_language.trim().to_owned(),
            subtitle_title: self.subtitle_title.trim().to_owned(),
            attachment_paths: self.attachment_paths.iter()
                .map(|p| PathBuf::from(p.trim()))
                .filter(|p| !p.as_os_str().is_empty())
                .collect(),
            lut: (!self.lut_path.trim().is_empty()).then(|| PathBuf::from(self.lut_path.trim())),
            hdr_to_sdr: self.hdr_to_sdr,
            convert_color_space: self.convert_color_space,
            hdr_mastering: self.hdr_mastering,
            hdr_mastering_peak: self.hdr_mastering_peak,
            hdr_max_cll: self.hdr_max_cll,
            hdr_max_fall: self.hdr_max_fall,
            source_color_primaries: String::new(),
            source_color_transfer: String::new(),
            source_color_matrix: String::new(),
            cut_ranges: Vec::new(),
            audio_track_language: self.audio_track_language.trim().to_owned(),
            audio_track_title: self.audio_track_title.trim().to_owned(),
            video_track_title: self.video_track_title.trim().to_owned(),
            frame_interpolation: self.frame_interpolation,
            fps_mode: self.fps_mode,
            watermark: (!self.watermark_path.trim().is_empty())
                .then(|| PathBuf::from(self.watermark_path.trim())),
            watermark_position: self.watermark_position,
            watermark_scale_percent: self.watermark_scale_percent,
            watermark_opacity: self.watermark_opacity,
            detection_threshold_db: self.detection_threshold_db,
            detection_min_duration: self.detection_min_duration,
            black_pixel_threshold: self.black_pixel_threshold,
            image_sequence_import: self.image_sequence_import,
            sequence_framerate: self.sequence_framerate,
            strip_metadata: self.strip_metadata,
            source_video_width: 0,
            output_dir: (!self.output_dir.is_empty()).then(|| PathBuf::from(&self.output_dir)),
            ffmpeg: resolve_tool("ffmpeg", &self.ffmpeg_path),
        }
    }
}

/// Use an explicit path first, then bundled tool adjacent to executable, then PATH.
pub fn resolve_tool(name: &str, configured: &str) -> PathBuf {
    if !configured.trim().is_empty() {
        return PathBuf::from(configured);
    }
    let executable = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    if let Ok(parent) = std::env::current_exe()
        .and_then(|exe| exe.parent().map(Path::to_path_buf).ok_or(std::io::ErrorKind::NotFound.into()))
    {
        let bundled = parent.join(&executable);
        if bundled.is_file() {
            return bundled;
        }
    }
    if let Some(managed) = crate::dependencies::managed_binary(name) {
        return managed;
    }
    PathBuf::from(executable)
}

/// The job-queue recovery file lives beside the settings.
pub fn queue_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("rust-encoder").join("queue.json"))
}

pub fn settings_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("rust-encoder").join("settings.json"))
}

/// Portable fallback settings file next to the executable, used when the
/// profile directory is not writable (e.g. antivirus blocking unsigned
/// executables from the user profile). See save_settings.
pub fn settings_fallback_path() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|dir| dir.join("rust-encoder-settings.json"))
}

/// Loads whichever of the profile or portable settings file is newer, so a
/// machine that can only save to the portable copy still resumes from it.
pub fn load_settings() -> Settings {
    let mut best: Option<(std::time::SystemTime, Settings)> = None;
    for path in [settings_path(), settings_fallback_path()].into_iter().flatten() {
        let Ok(mtime) = std::fs::metadata(&path).and_then(|m| m.modified()) else { continue };
        let Ok(contents) = std::fs::read_to_string(&path) else { continue };
        let Ok(parsed) = serde_json::from_str::<Settings>(&contents) else { continue };
        if best.as_ref().map_or(true, |(previous, _)| mtime > *previous) {
            best = Some((mtime, parsed));
        }
    }
    best.map(|(_, settings)| settings).unwrap_or_default()
}

pub fn save_settings(settings: &Settings) -> std::io::Result<()> {
    let content = serde_json::to_vec_pretty(settings).map_err(std::io::Error::other)?;
    if let Some(path) = settings_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if write_atomic_with_retry(&path, &content).is_ok() {
            return Ok(());
        }
    }
    // Some security software (ESET among them) blocks unsigned executables
    // from writing anywhere under the user profile; keep settings
    // functional by falling back to the portable file next to the exe.
    let fallback = settings_fallback_path()
        .ok_or_else(|| std::io::Error::other("config directory unavailable"))?;
    write_atomic_with_retry(&fallback, &content)
}

/// Atomic file replace with retry. Rename replaces the destination on modern
/// Windows and Unix; the previous file is never deleted before the replacement,
/// so a failed replace (e.g. antivirus holds the file) leaves old content intact.
///
/// Antivirus/Defender can hold a brief handle on a file it just scanned, so a
/// single-shot atomic save can fail with `Access is denied (os error 5)` right
/// after an earlier save. Retry a few times with a short backoff before giving
/// up; the last error is what the caller reports. Shared by the settings and
/// queue persistence paths.
pub fn write_atomic_with_retry(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut last_err = std::fs::write(&tmp, content).err();
    if last_err.is_none() {
        last_err = std::fs::rename(&tmp, path).err();
    }
    for attempt in 0..3 {
        if last_err.is_none() { return Ok(()); }
        std::thread::sleep(std::time::Duration::from_millis(100 * (attempt + 1)));
        if let Err(err) = std::fs::write(&tmp, content) {
            last_err = Some(err);
            continue;
        }
        last_err = std::fs::rename(&tmp, path).err();
    }
    match last_err {
        None => Ok(()),
        Some(err) => Err(err),
    }
}

fn default_hdr_mastering_peak() -> u16 { 1000 }

fn default_watermark_scale() -> u8 { 20 }

fn default_watermark_opacity() -> u8 { 100 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_preset_has_extension_and_label() {
        for preset in Preset::ALL {
            assert!(!preset.extension().is_empty());
            assert!(!preset.label().is_empty());
        }
    }
    #[test]
    fn settings_replace_keeps_only_new_valid_document() {
        let root = std::env::temp_dir().join(format!("encoder-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, br#"{"preset":"H264"}"#).unwrap();
        write_atomic_with_retry(&path, br#"{"preset":"Flac"}"#).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"preset":"Flac"}"#);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_profile_without_recent_audio_fields_loads_safe_defaults() {
        let json = r#"{"preset":"H264","quality":24}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.normalization_target_lufs, -16);
        assert_eq!(settings.frame_rate_denominator, 1);
        assert_eq!(settings.audio_equalizer_hz, 1000);
        assert_eq!(settings.audio_eq_bands_db, [0.0; 5]);
        assert_eq!(settings.video_detail_amount, 0);
        assert_eq!(settings.video_grain_amount, 0);
        assert_eq!(settings.video_nlmeans_strength, 0);
        assert_eq!(settings.video_deflicker_amount, 0);
        assert_eq!(settings.audio_offset_seconds, 0.0);
        assert_eq!(settings.audio_mix_secondary_stream, -1);
        assert!(settings.audio_mix_extra_tracks.is_empty());
        assert_eq!(settings.audio_fade_in_seconds, 0.0);
        assert_eq!(settings.audio_fade_out_seconds, 0.0);
        assert_eq!(settings.audio_highpass_hz, 0);
        assert_eq!(settings.audio_lowpass_hz, 0);
        assert!(!settings.two_pass_audio);
        assert!(settings.audio_replacement_path.is_empty());
        assert!(!settings.audio_swap_stereo);
        assert_eq!(settings.audio_channel_gains, [1.0; 8]);
        assert_eq!(settings.encode_options().audio_channel_extract, u8::MAX);
        assert_eq!(settings.encode_options().source_audio_channels, 0);
    }
    #[test]
    fn legacy_settings_without_gpu_fields_load_auto() {
        let json = r#"{"preset":"H264","quality":24}"#;
        let settings: Settings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.gpu_decoding, GpuAccel::Auto);
        assert_eq!(settings.gpu_filtering, GpuAccel::Auto);
        assert_eq!(settings.encode_options().gpu_decoding, GpuAccel::Auto);
        assert_eq!(settings.encode_options().gpu_filtering, GpuAccel::Auto);
    }
    #[test]
    fn settings_json_roundtrip() {
        let mut a = Settings::default();
        a.preset = Preset::Flac;
        a.target_width = 1280;
        let b: Settings = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(b.preset, Preset::Flac);
        assert_eq!(b.target_width, 1280);
    }
}

fn default_fps_denominator() -> u32 { 1 }

fn default_normalization_target_lufs() -> i8 { -16 }

fn default_audio_equalizer_hz() -> u32 { 1000 }

fn default_audio_mix_secondary_stream() -> i32 { -1 }

fn default_audio_channel_gains() -> [f32; 8] { [1.0; 8] }

