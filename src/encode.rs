use crate::{media::{ChildGuard, MediaInfo, run_tool_output}, model::{AudioCodec, ColorSignal, EncodeOptions, GpuAccel, HardwareEncoder, Preset}};
use crossbeam_channel::Sender;
use std::{
    collections::VecDeque, ffi::OsString, fs::{self, File, OpenOptions}, io::{BufRead, BufReader, Write},
    path::{Path, PathBuf}, process::{Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    thread, time::Duration,
};

#[derive(Debug)]
pub enum Event {
    Probed { id: u64, result: Result<MediaInfo, String> },
    PreviewReady { id: u64, seek_ms: u64, result: Result<crate::media::Thumbnail, String> },
    WaveformReady { id: u64, result: Result<crate::media::Thumbnail, String> },
    Started { id: u64, output: PathBuf },
    Progress { id: u64, elapsed_sec: f64, speed: String, pass: u8 },
    Completed { id: u64, output: PathBuf },
    Failed { id: u64, message: String },
    Cancelled { id: u64 },
    /// A yt-dlp download finished and its file should join the queue.
    Downloaded { id: u64, path: PathBuf },
    DownloadFailed { id: u64, message: String },
    /// A/V start-drift measurement finished for the selected job.
    DriftReady { id: u64, result: Result<Option<f64>, String> },
}

pub fn validate_options(options: &EncodeOptions) -> Result<(), String> {
    if options.quality > 51 { return Err("Quality (CRF) must be between 0 and 51".into()); }
    if !matches!(options.output_bit_depth, 0 | 8 | 10) {
        return Err("Output bit depth must be Auto, 8-bit or 10-bit".into());
    }
    if options.output_bit_depth > 0 && !matches!(options.preset,
        Preset::H264 | Preset::H265 | Preset::Av1 | Preset::Vp9) {
        return Err("Explicit bit depth is only available for H.264, H.265, AV1 and VP9".into());
    }
    if options.output_bit_depth == 10 && (
        !matches!(options.preset, Preset::H265 | Preset::Av1 | Preset::Vp9)
        || options.hardware_encoder != HardwareEncoder::Software
    ) {
        return Err("10-bit output requires software HEVC, AV1 or VP9 encoding".into());
    }
    if options.color_signal != ColorSignal::Automatic {
        if !matches!(options.preset, Preset::H264 | Preset::H265 | Preset::Av1 | Preset::Vp9) {
            return Err("Color signaling requires a video encoding preset".into());
        }
        if matches!(options.color_signal, ColorSignal::Bt2020Pq | ColorSignal::Bt2020Hlg)
            && (options.output_bit_depth != 10
                || !matches!(options.preset, Preset::H265 | Preset::Av1)
                || options.hardware_encoder != HardwareEncoder::Software)
        {
            return Err("HDR PQ/HLG tags require software H.265 or AV1 with 10-bit output; signaling does not convert SDR to HDR".into());
        }
    }
    if matches!(options.preset, Preset::ProRes | Preset::Dnxhr)
        && (options.use_video_bitrate || options.max_video_bitrate_kbps > 0)
    {
        return Err("ProRes/DNxHR use fixed professional profiles, not target or peak bitrate controls".into());
    }
    // DNxHD has no quality/CRF control: its encoder only accepts the discrete
    // bitrate profiles defined for the source resolution, so a target bitrate
    // is mandatory. FFmpeg lists the rates valid for the resolution on mismatch.
    if options.preset == Preset::Dnxhd && !options.use_video_bitrate {
        return Err("DNxHD encodes at fixed discrete bitrate profiles; switch on target bitrate and pick a DNxHD rate (FFmpeg lists the rates valid for your resolution when they mismatch)".into());
    }
    if matches!(options.preset, Preset::H264 | Preset::H265)
        && options.hardware_encoder == HardwareEncoder::VideoToolbox
        && !options.use_video_bitrate
    {
        return Err("VideoToolbox does not support this constant-quality control; select target bitrate".into());
    }
    if options.encoder_speed > 2 { return Err("Encoder speed must be 0–2".into()); }
    if options.two_pass {
        if !options.use_video_bitrate {
            return Err("Two-pass requires target bitrate, not constant quality (CRF)".into());
        }
        if options.hardware_encoder != HardwareEncoder::Software
            || !matches!(options.preset, Preset::H264 | Preset::H265 | Preset::Vp9) {
            return Err("Two-pass requires software H.264, H.265 or VP9".into());
        }
    }
    if options.encoder_threads > 32 { return Err("Encoder threads must be 0–32".into()); }
    if options.keyframe_interval > 1000 { return Err("Keyframe interval must be 0–1000".into()); }
    if options.max_video_bitrate_kbps > 0 && !options.use_video_bitrate {
        return Err("Peak bitrate requires target-bitrate mode; it is ignored in constant-quality mode".into());
    }
    if options.use_video_bitrate && options.preset.video() {
        if !(100..=100_000).contains(&options.video_bitrate_kbps) {
            return Err("Target bitrate must be 100–100000 kb/s".into());
        }
        if options.max_video_bitrate_kbps != 0 && (options.max_video_bitrate_kbps < options.video_bitrate_kbps
            || options.max_video_bitrate_kbps > 200_000) {
            return Err("Peak bitrate must be at least target and ≤ 200000 kb/s".into());
        }
    }
    if options.target_width != 0 && (options.target_width < 64 || options.target_width > 16384) {
        return Err("Target width must be 0 (original) or 64–16384".into());
    }
    if options.audio_bitrate_kbps < 32 || options.audio_bitrate_kbps > 512 {
        return Err("Audio bitrate must be 32–512 kb/s".into());
    }
    if !options.start_seconds.is_finite() || options.start_seconds < 0.0
        || !options.end_seconds.is_finite() || options.end_seconds < 0.0 {
        return Err("Trim positions must be finite and nonnegative".into());
    }
    if options.end_seconds != 0.0 && options.end_seconds <= options.start_seconds {
        return Err("Trim end must be greater than start (or 0 to disable)".into());
    }
    // FFmpeg command arguments use millisecond precision. Reject sub-ms
    // ranges that would round to zero or a negative effective duration.
    if options.end_seconds > 0.0 {
        let start_ms = (options.start_seconds * 1000.0).round();
        let duration_ms = ((options.end_seconds - options.start_seconds) * 1000.0).round();
        if !start_ms.is_finite() || !duration_ms.is_finite() || duration_ms < 1.0 {
            return Err("Trim interval must be at least one millisecond".into());
        }
    }
    if !options.brightness.is_finite() || !(-1.0..=1.0).contains(&options.brightness)
        || !options.contrast.is_finite() || !(0.0..=2.0).contains(&options.contrast)
        || !options.saturation.is_finite() || !(0.0..=3.0).contains(&options.saturation)
        || !options.gamma.is_finite() || !(0.1..=4.0).contains(&options.gamma) {
        return Err("Color settings out of range or non-finite".into());
    }
    if !(-10..=10).contains(&options.video_detail_amount)
        || options.video_grain_amount > 100
        || options.video_nlmeans_strength > 10
        || options.video_deflicker_amount > 100 {
        return Err("Video detail, grain, NLMeans or deflicker setting is out of range".into());
    }
    if !matches!(options.audio_channels, 0 | 1 | 2 | 6) {
        return Err("Audio channels: choose source (0), mono (1), stereo (2) or 5.1 (6)".into());
    }
    if options.audio_sample_rate != 0 && !(8_000..=192_000).contains(&options.audio_sample_rate) {
        return Err("Sample rate must be 0 (source) or 8000–192000 Hz".into());
    }
    if !(-31..=-5).contains(&options.normalization_target_lufs) {
        return Err("Normalization target must be between -31 and -5 LUFS".into());
    }
    if options.audio_eq_bands_db.iter().any(|gain| !gain.is_finite() || !(-24.0..=24.0).contains(gain)) {
        return Err("Graphic EQ bands must be between -24 and +24 dB".into());
    }
    if !options.audio_equalizer_db.is_finite()
        || !(-24.0..=24.0).contains(&options.audio_equalizer_db) {
        return Err("Equalizer gain must be between -24 and +24 dB".into());
    }
    if options.audio_equalizer_db != 0.0
        && !(20..=20_000).contains(&options.audio_equalizer_hz) {
        return Err("Equalizer center frequency must be 20–20000 Hz".into());
    }
    for (label, hz) in [("High-pass", options.audio_highpass_hz),
        ("Low-pass", options.audio_lowpass_hz)] {
        if hz != 0 && !(20..=20_000).contains(&hz) {
            return Err(format!("{label} cutoff must be 0 (off) or 20–20000 Hz"));
        }
    }
    if options.audio_highpass_hz != 0 && options.audio_lowpass_hz != 0
        && options.audio_highpass_hz >= options.audio_lowpass_hz {
        return Err("High-pass cutoff must be below low-pass cutoff".into());
    }
    if !options.audio_offset_seconds.is_finite()
        || !(-600.0..=600.0).contains(&options.audio_offset_seconds) {
        return Err("Audio offset must be between -600 and 600 seconds".into());
    }
    if options.audio_gain_db.is_finite() && (-30.0..=30.0).contains(&options.audio_gain_db) {
        // Gain is valid; check dependent audio controls below.
    } else {
        return Err("Audio gain must be finite and between -30 and +30 dB".into());
    }
    // Replace the source audio of a video export with an external file.
    if options.audio_replacement.is_some() {
        if !options.preset.video() && options.preset != Preset::ReplaceAudio {
            return Err("Audio replacement applies to video encoding functions; encode the audio file directly instead".into());
        }
        if options.audio_mix_secondary_stream >= 0 {
            return Err("Audio replacement cannot be combined with source-track mixing".into());
        }
        if options.audio_stream == -2 {
            return Err("Select an audio track of the replacement file instead of disabling audio".into());
        }
    }
    // The dedicated replace-audio function exists only to swap that track.
    if options.preset == Preset::ReplaceAudio && options.audio_replacement.is_none() {
        return Err("The replace-audio function needs a replacement audio file".into());
    }
    // Subtitle rendering (burn-in) needs a video re-encode and a source track.
    if options.subtitle_burn_in {
        if !options.preset.video() {
            return Err("Subtitle burn-in requires a video encoding function".into());
        }
        if options.external_subtitle.is_none() && options.subtitle_stream < 0 {
            return Err("Burn-in needs an embedded subtitle track or an external subtitle file".into());
        }
        if !matches!(options.subtitle_burn_font_size, 0 | 8..=72) {
            return Err("Subtitle font size must be 0 (renderer default) or 8–72".into());
        }
        if options.subtitle_burn_margin > 999 {
            return Err("Subtitle vertical margin must be 0 (default)–999 pixels".into());
        }
    }
    if let Some(external) = &options.external_subtitle {
        if !options.preset.video() {
            return Err("External subtitles apply to video encoding functions".into());
        }
        if external.as_os_str().is_empty() {
            return Err("External subtitle path is empty".into());
        }
    }
    if !options.subtitle_language.is_empty() {
        let valid = options.subtitle_language.len() == 3
            && options.subtitle_language.chars().all(|c| c.is_ascii_alphabetic());
        if !valid {
            return Err("Subtitle language must be a three-letter ISO 639 code (e.g. eng, fra)".into());
        }
    }
    if options.subtitle_title.len() > 128 {
        return Err("Subtitle title must be 128 characters or fewer".into());
    }
    if !options.audio_track_language.is_empty() {
        let valid = options.audio_track_language.len() == 3
            && options.audio_track_language.chars().all(|c| c.is_ascii_alphabetic());
        if !valid {
            return Err("Audio track language must be a three-letter ISO 639 code (e.g. eng, fra)".into());
        }
    }
    if options.audio_track_title.len() > 128 {
        return Err("Audio track title must be 128 characters or fewer".into());
    }
    if options.video_track_title.len() > 128 {
        return Err("Video track title must be 128 characters or fewer".into());
    }
    if !options.attachment_paths.is_empty() && options.preset != Preset::RemuxMkv {
        return Err("Attachments are added by the MKV rewrap function".into());
    }
    if options.attachment_paths.len() > 16 {
        return Err("At most 16 files can be attached per rewrap".into());
    }
    // Color management: LUTs, HDR→SDR tone mapping and space conversion.
    if let Some(lut) = &options.lut {
        if !options.preset.video() {
            return Err("LUTs apply to video encoding functions".into());
        }
        if lut.as_os_str().is_empty() { return Err("LUT path is empty".into()); }
    }
    if options.hdr_to_sdr && options.convert_color_space != 0 {
        // Error text is shown in the GUI notice bar, so it sticks to glyphs
        // covered by the bundled font chain (no U+2192 arrow: tofu).
        return Err("Choose either HDR-to-SDR tone mapping or a color space conversion, not both".into());
    }
    if options.hdr_to_sdr {
        if !options.preset.video() {
            return Err("HDR-to-SDR tone mapping requires a video encoding function".into());
        }
        if matches!(options.color_signal, ColorSignal::Bt2020Pq | ColorSignal::Bt2020Hlg) {
            return Err("HDR-to-SDR outputs SDR; remove the HDR color signal tags".into());
        }
        // Refuse tone mapping a stream already known to be SDR.
        let transfer = options.source_color_transfer.trim().to_ascii_lowercase();
        if matches!(transfer.as_str(),
            "bt709" | "gamma22" | "gamma28" | "smpte170m" | "bt601-6-625" | "bt601-6-525") {
            return Err("This video's transfer characteristics are SDR; HDR-to-SDR needs an HDR source".into());
        }
    }
    if options.convert_color_space != 0 {
        if !options.preset.video() {
            return Err("Color space conversion requires a video encoding function".into());
        }
        if !matches!(options.convert_color_space, 1 | 2) {
            return Err("Color conversion: choose BT.709 (1) or BT.2020 (2)".into());
        }
        if options.color_signal != ColorSignal::Automatic {
            return Err("Color tags are set automatically for color space conversion".into());
        }
    }
    // Multi-cut (EDL) exports re-encode the kept ranges into one output.
    if !options.cut_ranges.is_empty() {
        if !(options.preset.video() || options.preset.audio_only()) {
            return Err("Merged clip exports require an encoding function (trim needs re-encoding)".into());
        }
        if options.cut_ranges.len() > 64 {
            return Err("A merged export can combine at most 64 clips".into());
        }
        if options.start_seconds > 0.0 || options.end_seconds > 0.0 {
            return Err("Merged clips cannot also use a single trim range".into());
        }
        if options.two_pass {
            return Err("Merged clip exports do not support two-pass video rate control".into());
        }
        if options.subtitle_burn_in {
            return Err("Subtitles cannot be burned into a merged clip export".into());
        }
        if options.preset.video() && (options.subtitle_stream >= 0 || options.external_subtitle.is_some()) {
            return Err("Merged clip exports cannot mux subtitles (cut timestamps would not match)".into());
        }
        if options.audio_replacement.is_some() || options.audio_mix_secondary_stream >= 0 {
            return Err("Merged clip exports use a single source track; audio replacement and mixing are unavailable".into());
        }
        for &(start, end) in &options.cut_ranges {
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end - start < 0.001 {
                return Err("Every marked clip needs finite bounds at least 1 ms long".into());
            }
        }
    }
    // Frame interpolation, rate mode and watermarks.
    if options.frame_interpolation {
        if !options.preset.video() {
            return Err("Frame interpolation requires a video encoding function".into());
        }
        if options.frame_rate == 0 && options.frame_rate_numerator == 0 {
            return Err("Frame interpolation needs a target frame rate".into());
        }
    }
    if options.fps_mode != 0 {
        if !options.preset.video() && !matches!(options.preset,
            Preset::RemuxMkv | Preset::RemuxMp4 | Preset::RemuxMov | Preset::VideoOnly) {
            return Err("Frame rate mode applies to video functions".into());
        }
        if !matches!(options.fps_mode, 1 | 2) {
            return Err("Frame rate mode: choose constant (1) or variable (2)".into());
        }
        if options.fps_mode == 2 && (options.frame_rate != 0 || options.frame_rate_numerator != 0) {
            return Err("Variable frame rate passthrough cannot also convert to a fixed frame rate".into());
        }
    }
    if let Some(watermark) = &options.watermark {
        if !options.preset.video() {
            return Err("Watermarks apply to video encoding functions".into());
        }
        if !options.cut_ranges.is_empty() {
            return Err("Merged clip exports do not support watermarks".into());
        }
        if !(1..=100).contains(&options.watermark_scale_percent) {
            return Err("Watermark scale must be 1–100 percent of the output width".into());
        }
        if !(1..=100).contains(&options.watermark_opacity) {
            return Err("Watermark opacity must be 1–100 percent".into());
        }
        if watermark.as_os_str().is_empty() { return Err("Watermark path is empty".into()); }
    }
    // Image sequence exports are frame dumps: audio, subtitles and encoder
    // bitrate tuning cannot ride along.
    if matches!(options.preset, Preset::PngSequence | Preset::JpegSequence
        | Preset::TiffSequence) {
        if options.audio_stream != -2 {
            return Err("Image sequences cannot include audio".into());
        }
        if options.subtitle_stream >= 0 {
            return Err("Image sequences cannot include subtitle streams".into());
        }
        if options.use_video_bitrate {
            return Err("Image sequences have no video bitrate; clear the bitrate override".into());
        }
        if options.output_bit_depth != 0 {
            return Err("Image sequences are 8-bit RGB exports; clear the bit depth".into());
        }
    }
    // Embedded subtitle muxing only works in containers whose muxer supports
    // subtitle tracks. The MXF broadcast wrappers, AVI, ASF/WMV, MPEG program
    // streams and Ogg reject them (verified against the bundled FFmpeg); fail
    // with an actionable message instead of an obscure muxer error.
    if options.preset.video() && !options.subtitle_burn_in
        && (options.subtitle_stream >= 0 || options.external_subtitle.is_some())
        && !matches!(options.preset,
            Preset::H264 | Preset::H265 | Preset::H266 | Preset::Av1 | Preset::Vp8 | Preset::Vp9
            | Preset::ProRes | Preset::Dnxhd | Preset::Dnxhr | Preset::CineForm | Preset::Hap
            | Preset::QtAnimation | Preset::Uncompressed | Preset::Mjpeg | Preset::Dv
            | Preset::Ffv1 | Preset::Bluray)
    {
        return Err(format!(
            "The {} output cannot contain a subtitle stream; burn subtitles into the video or choose an MKV/MP4/MOV/WebM function",
            options.preset.extension()));
    }
    // Detection thresholds (analysis functions).
    if !(options.preset.report() || options.preset == Preset::FrameMd5) {
        if options.detection_threshold_db != 0.0 || options.detection_min_duration != 0.0
            || options.black_pixel_threshold != 0 {
            return Err("Detection thresholds apply to the analysis functions".into());
        }
    }
    if options.detection_threshold_db != 0.0
        && !(-100.0..=-10.0).contains(&options.detection_threshold_db) {
        return Err("Detection threshold must be between -100 and -10 dB".into());
    }
    if options.detection_min_duration != 0.0
        && !(0.05..=3600.0).contains(&options.detection_min_duration) {
        return Err("Detection minimum duration must be 0.05–3600 seconds".into());
    }
    if options.black_pixel_threshold > 100 {
        return Err("Black pixel threshold must be 0–100 percent".into());
    }
    if options.hdr_mastering {
        let hdr10 = options.preset == Preset::H265
            && options.hardware_encoder == HardwareEncoder::Software
            && options.output_bit_depth == 10
            && options.color_signal == ColorSignal::Bt2020Pq;
        if !hdr10 {
            return Err("HDR mastering metadata requires software HEVC 10-bit with the BT.2020 PQ signal".into());
        }
        if !(100..=10000).contains(&options.hdr_mastering_peak) {
            return Err("Mastering peak luminance must be 100–10000 nits".into());
        }
        // u16 naturally caps MaxCLL/MaxFALL at 65535 nits.
    }
    // Accurate (measured) loudness normalization.
    if options.two_pass_audio {
        if !options.normalize_audio {
            return Err("Accurate two-pass normalization requires loudness normalization to be enabled".into());
        }
        if !(options.preset.video() || options.preset.audio_only()) {
            return Err("Accurate two-pass normalization requires an encoding function".into());
        }
        if options.audio_stream == -2 {
            return Err("Accurate two-pass normalization requires an enabled audio stream".into());
        }
        if options.audio_mix_secondary_stream >= 0 {
            return Err("Accurate two-pass normalization requires a single unmixed audio track".into());
        }
    }
    if options.preset == Preset::SplitAudio && options.audio_channel_extract == u8::MAX {
        return Err("Split audio exports one channel per job; the queue expands it per channel".into());
    }
    // Channel-by-channel remix through FFmpeg's pan filter.
    if options.audio_channel_extract != u8::MAX {
        if options.audio_channel_extract > 7 {
            return Err("Channel extraction index must be 0–7".into());
        }
        if options.audio_channels > 1 {
            return Err("Channel extraction outputs one mono channel".into());
        }
        if options.audio_swap_stereo || options.audio_channels == 6
            || options.audio_channel_gains.iter().any(|g| *g != 1.0) {
            return Err("Channel extraction cannot be combined with remixing; extract first, then remix".into());
        }
    }
    if remix_needed(options) {
        if options.audio_channel_gains.iter().any(|g| !g.is_finite() || !(0.0..=4.0).contains(g)) {
            return Err("Channel gains must be finite and between 0.0 and 4.0".into());
        }
        if options.audio_channels > 1 && options.audio_channels != 2 && options.audio_channels != 6 {
            return Err("Output channels: choose source (0), mono (1), stereo (2) or 5.1 (6)".into());
        }
        if options.audio_stream == -2 {
            return Err("Channel remixing requires an enabled audio stream".into());
        }
    } else if options.audio_channels > 2 && options.audio_channels != 6 {
        return Err("Audio channels: choose source (0), mono (1), stereo (2) or 5.1 (6)".into());
    }
    // All audio filters, including loudness normalization, require an encoder.
    // Never silently discard a requested normalization during stream copy.
    for (label, duration) in [
        ("Audio", options.audio_fade_in_seconds),
        ("Video", options.video_fade_in_seconds),
        ("Audio", options.audio_fade_out_seconds),
        ("Video", options.video_fade_out_seconds),
    ] {
        if !duration.is_finite() || !(0.0..=600.0).contains(&duration) {
            return Err(format!("{label} fade-in duration must be 0–600 seconds"));
        }
    }
    if options.audio_fade_out_seconds > 0.0 || options.video_fade_out_seconds > 0.0 {
        if options.end_seconds <= options.start_seconds {
            return Err("Fade-out requires a specified trim end to determine its start time".into());
        }
        let duration = options.end_seconds - options.start_seconds;
        if options.audio_fade_out_seconds as f64 > duration
            || options.video_fade_out_seconds as f64 > duration {
            return Err("Fade-out duration exceeds the selected trim range".into());
        }
    }
    if (options.video_fade_in_seconds > 0.0 || options.video_fade_out_seconds > 0.0)
        && !options.preset.video() {
        return Err("Video fade-in requires a video encoding preset".into());
    }
    if options.audio_mix_secondary_stream < -1 || options.audio_mix_secondary_stream > 31 {
        return Err("Secondary audio mix track must be -1 (disabled) or 0–31".into());
    }
    if options.audio_mix_extra_tracks.len() > 6 {
        return Err("At most eight audio tracks can be mixed".into());
    }
    if !options.audio_mix_extra_tracks.is_empty() && options.audio_mix_secondary_stream < 0 {
        return Err("Select a secondary audio track before adding more tracks".into());
    }
    if options.audio_mix_secondary_stream >= 0 {
        if options.audio_stream < 0 || options.audio_stream > 31 {
            return Err("Select a specific primary audio track before mixing".into());
        }
        if options.audio_stream == options.audio_mix_secondary_stream {
            return Err("Cannot mix an audio track with itself".into());
        }
        let mut seen = vec![options.audio_stream as u8, options.audio_mix_secondary_stream as u8];
        for &extra in &options.audio_mix_extra_tracks {
            if extra > 31 || seen.contains(&extra) {
                return Err(format!("Audio mix track #{extra} is out of range or selected twice"));
            }
            seen.push(extra);
        }
    }
    let audio_processing = options.audio_mix_secondary_stream >= 0
        || options.audio_channel_extract != u8::MAX
        || options.audio_channels != 0 || options.audio_sample_rate != 0
        || options.audio_gain_db != 0.0 || options.normalize_audio
        || options.audio_fade_in_seconds > 0.0 || options.audio_fade_out_seconds > 0.0
        || options.audio_offset_seconds != 0.0
        || options.audio_highpass_hz != 0 || options.audio_lowpass_hz != 0
        || options.audio_equalizer_db != 0.0
        || options.audio_eq_bands_db.iter().any(|gain| *gain != 0.0);
    if audio_processing && !(options.preset.video() || options.preset.audio_only()
        || options.preset == Preset::ReplaceAudio) {
        return Err("Audio processing requires an encoding preset, not stream copy or analysis".into());
    }
    if audio_processing && options.audio_stream == -2 {
        return Err("Audio processing requires an enabled audio stream".into());
    }
    // The Copy/None audio options bypass the encoder, so every audio filter
    // would be silently dropped; refuse the contradictory combination early.
    if audio_processing && matches!(options.audio_codec, AudioCodec::Copy | AudioCodec::None) {
        return Err("Audio processing requires an encoded audio track; the Copy and None audio options discard filters".into());
    }
    // Cut without re-encoding copies every source stream unchanged. Its
    // command is fixed (-map 0 -c copy ...), so an audio codec override
    // would be silently dropped; refuse it explicitly. Every other
    // encode-time control (audio/video filters, burn-in, LUTs, rate
    // control, EDL merging) is already refused above because Cut is
    // neither a video nor an audio-only preset.
    if options.preset == Preset::Cut && options.audio_codec != AudioCodec::Auto {
        return Err("Cut without re-encoding keeps every source stream; clear the audio codec override".into());
    }
    // Integer cross-multiplication avoids floating-point rounding and the
    // Rust parsing ambiguity around `as f64 < ...` in this comparison.
    let fps_num = u64::from(options.frame_rate_numerator);
    let fps_den = u64::from(options.frame_rate_denominator);
    if fps_num > 0 && (fps_den == 0 || fps_num < fps_den || fps_num > fps_den * 240) {
        return Err("Rational frame rate must be between 1 and 240 FPS".into());
    }
    if options.frame_rate > 240 {
        return Err("Frame rate must be 0 (original) or 1–240".into());
    }
    if options.crop_width != 0 || options.crop_height != 0 {
        if options.crop_width < 2 || options.crop_height < 2 || options.crop_width > 16384 || options.crop_height > 16384 {
            return Err("Crop width and height must both be 2–16384".into());
        }
    }
    if !matches!(options.rotate_degrees, 0 | 90 | 180 | 270) {
        return Err("Rotation must be 0, 90, 180 or 270 degrees".into());
    }
    if options.audio_stream < -2 || options.subtitle_stream < -1 {
        return Err("Invalid audio or subtitle stream index".into());
    }
    if options.hardware_encoder != HardwareEncoder::Software
        && options.hardware_encoder.codec(options.preset).is_none() {
        return Err("This hardware encoder supports H.264/H.265 only. Switch to CPU/software for other functions".into());
    }
    if !options.preset.video() && (
        options.frame_rate != 0 || options.frame_rate_numerator != 0 || options.crop_width != 0 || options.crop_height != 0 ||
        options.rotate_degrees != 0 || options.flip_horizontal || options.flip_vertical || options.target_width != 0
        || options.deinterlace || options.broadcast_video_limiter || options.denoise || options.sharpen
        || options.video_detail_amount != 0 || options.video_grain_amount != 0
        || options.video_nlmeans_strength != 0 || options.video_deflicker_amount != 0
        || options.brightness != 0.0 || options.contrast != 1.0
        || options.saturation != 1.0 || options.gamma != 1.0
    ) {
        return Err("Video filters require a video-encoding function. Disable filters for copying, extraction or audio functions".into());
    }
    Ok(())
}

pub fn expected_duration(info: &MediaInfo, settings: &EncodeOptions) -> Option<f64> {
    let input_end = info.duration_sec.unwrap_or(f64::INFINITY);
    let desired_end = if settings.end_seconds == 0.0 { input_end } else { settings.end_seconds.min(input_end) };
    let duration = desired_end - settings.start_seconds;
    duration.is_finite().then_some(duration).filter(|v| *v > 0.0)
}

/// True when the FFmpeg `pan` filter must take over channel handling
/// (extraction, per-channel gains, stereo swap or a 5.1 layout request).
/// Simple mono/stereo conversions keep using `-ac`.
fn remix_needed(o: &EncodeOptions) -> bool {
    o.audio_channel_extract != u8::MAX || o.audio_swap_stereo || o.audio_channels == 6
        || o.audio_channel_gains.iter().any(|g| *g != 1.0)
}

/// Build the pan filter for channel-by-channel remix or extraction.
/// FFmpeg's pan hard-errors when an output references an input channel that
/// does not exist, so only probed-present channels are ever referenced.
fn remix_pan_filter(o: &EncodeOptions) -> Result<Option<String>, String> {
    if !remix_needed(o) { return Ok(None); }
    let sources = o.source_audio_channels as usize;
    if !(1..=8).contains(&sources) {
        return Err("Channel remix requires the source audio channel count; wait for media inspection".into());
    }
    let gains = &o.audio_channel_gains;
    // One pan term = downmix coefficient × per-channel gain, then the input
    // channel index. A zero coefficient keeps a valid reference (zero gain)
    // because pan rejects unreferenced constant-only outputs.
    let term = |coefficient: f32, index: usize| format!("{:.3}*c{index}", coefficient * gains[index]);
    let sum = |parts: Vec<String>| parts.join("+");
    if o.audio_channel_extract != u8::MAX {
        let index = o.audio_channel_extract as usize;
        if index >= sources {
            return Err(format!("Channel #{index} does not exist (this stream has {sources} channels)"));
        }
        return Ok(Some(format!("pan=mono|c0=1.000*c{index}")));
    }
    // Output layout selection.
    let (layout, out_channels): (&str, usize) = match o.audio_channels {
        1 => ("mono", 1),
        2 => ("stereo", 2),
        6 => ("5.1", 6),
        _ => (match sources {
            1 => "mono", 2 => "stereo", 3 => "3.0", 4 => "quad",
            5 => "5.0", 6 => "5.1", 7 => "6.1", _ => "7.1",
        }, sources),
    };
    let mut defs: Vec<String> = Vec::with_capacity(out_channels);
    match (o.audio_channels, sources) {
        (1, _) => defs.push(format!("c0={}", sum((0..sources).map(|i| term(1.0, i)).collect()))),
        (2, 1) => {
            defs.push(format!("c0={}", term(1.0, 0)));
            defs.push(format!("c1={}", term(1.0, 0)));
        }
        (2, 2) => {
            defs.push(format!("c0={}", term(1.0, 0)));
            defs.push(format!("c1={}", term(1.0, 1)));
        }
        (2, _) => {
            // ITU-style downmix with per-channel gains.
            let mut left = vec![term(1.0, 0), term(0.707, 2)];
            let mut right = vec![term(1.0, 1), term(0.707, 2)];
            if sources > 4 { left.push(term(0.707, 4)); }
            if sources > 5 { right.push(term(0.707, 5)); }
            if sources > 6 { left.push(term(0.707, 6)); right.push(term(0.707, 7)); }
            defs.push(format!("c0={}", sum(std::mem::take(&mut left))));
            defs.push(format!("c1={}", sum(std::mem::take(&mut right))));
        }
        (6, _) => {
            // 5.1 output: pass channels through when present, otherwise
            // synthesize a phantom center from the front pair and zero
            // the remaining outputs (as a real reference with zero gain).
            let front = |index: usize| if index < sources { term(1.0, index) }
                else if index == 2 { format!("{}+{}", term(0.707, 0), term(0.707, 1)) }
                else { "0.000*c0".to_owned() };
            for index in [0usize, 1, 2, 3, 4, 5] {
                defs.push(format!("c{index}={}", front(index)));
            }
        }
        _ => {
            for index in 0..out_channels {
                defs.push(format!("c{index}={}", term(1.0, index)));
            }
        }
    }
    if o.audio_swap_stereo {
        // Swap the first two output channels' contents.
        if defs.len() >= 2 {
            defs.swap(0, 1);
            for def in defs.iter_mut().take(2) {
                *def = def.replacen("c0=", "ctmp=", 1).replacen("c1=", "c0=", 1).replacen("ctmp=", "c1=", 1);
            }
        }
    }
    Ok(Some(format!("pan={layout}|{}", defs.join("|"))))
}

fn audio_filters(o: &EncodeOptions, measurement: Option<&LoudnessMeasure>) -> Result<Vec<String>, String> {
    let mut filters = Vec::new();
    if let Some(pan) = remix_pan_filter(o)? {
        filters.push(pan);
    }
    if o.audio_offset_seconds > 0.0 {
        filters.push(format!("adelay={:.0}:all=1", o.audio_offset_seconds as f64 * 1000.0));
    } else if o.audio_offset_seconds < 0.0 {
        filters.push(format!("atrim=start={:.3},asetpts=PTS-STARTPTS",
            -o.audio_offset_seconds));
    }
    if o.audio_highpass_hz > 0 { filters.push(format!("highpass=f={}", o.audio_highpass_hz)); }
    if o.audio_lowpass_hz > 0 { filters.push(format!("lowpass=f={}", o.audio_lowpass_hz)); }
    for (freq, gain) in [100, 300, 1000, 3000, 10000].into_iter()
        .zip(o.audio_eq_bands_db) {
        if gain != 0.0 {
            filters.push(format!("equalizer=f={freq}:t=q:w=1:g={gain:.2}"));
        }
    }
    if o.audio_equalizer_db != 0.0 {
        filters.push(format!("equalizer=f={}:t=q:w=1:g={:.2}",
            o.audio_equalizer_hz, o.audio_equalizer_db));
    }
    if o.audio_gain_db != 0.0 { filters.push(format!("volume={:.2}dB", o.audio_gain_db)); }
    if o.normalize_audio {
        match measurement {
            // Pass two uses the values measured by pass one for accurate
            // linear normalization to the integrated-loudness target.
            Some(measured) => filters.push(format!(
                "loudnorm=I={}:TP=-1.5:LRA=11:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:measured_thresh={:.2}:offset={:.2}:linear=true",
                o.normalization_target_lufs, measured.input_i, measured.input_tp,
                measured.input_lra, measured.input_thresh, measured.target_offset)),
            None => filters.push(format!("loudnorm=I={}:TP=-1.5:LRA=11", o.normalization_target_lufs)),
        }
    }
    if o.audio_fade_in_seconds > 0.0 {
        // Delayed audio begins after the inserted silence. Fade in when
        // content becomes audible, not during the silent delay.
        filters.push(format!("afade=t=in:st={:.3}:d={:.3}",
            o.audio_offset_seconds.max(0.0), o.audio_fade_in_seconds));
    }
    if o.audio_fade_out_seconds > 0.0 {
        filters.push(format!("afade=t=out:st={:.3}:d={:.3}",
            (o.end_seconds - o.start_seconds - o.audio_fade_out_seconds as f64).max(0.0), o.audio_fade_out_seconds));
    }
    Ok(filters)
}

/// Shared input topology for exported mixes and native PCM preview.
/// Callers validate track indices before constructing the filter.
pub fn mixed_audio_inputs(tracks: &[usize]) -> String {
    let mut graph = String::new();
    for &track in tracks {
        graph.push_str(&format!("[0:a:{track}]"));
    }
    graph.push_str(&format!(
        "amix=inputs={}:duration=longest:dropout_transition=0:normalize=1",
        tracks.len(),
    ));
    graph
}

/// Combine 2–8 selected audio tracks, then apply audio corrections once.
fn mixed_audio_filter_graph(o: &EncodeOptions) -> Result<String, String> {
    let mut tracks = vec![o.audio_stream as usize, o.audio_mix_secondary_stream as usize];
    tracks.extend(o.audio_mix_extra_tracks.iter().map(|&t| usize::from(t)));
    let mut graph = mixed_audio_inputs(&tracks);
    let effects = audio_filters(o, None)?;
    if !effects.is_empty() {
        graph.push(',');
        graph.push_str(&effects.join(","));
    }
    graph.push_str("[mixed_audio]");
    Ok(graph)
}

/// Escape a path used as the `subtitles` filter filename. FFmpeg parses the
/// value twice (graph tokens, then filter options) and additionally reads ':'
/// as a URL protocol separator when opening, so a colon-bearing path needs
/// the `file:` protocol prefix. Verified against quote/colon/comma/backslash
/// fixtures; a wrong rule produces silent subtitle loss, not an error.
pub fn escape_subtitles_path(path: &str) -> String {
    escape_filter_path(path, true)
}

/// Escape a path used as a filter option value. FFmpeg parses the value
/// twice (graph tokens, then filter options), so `\`, `:`, `'`, `,`, `[`,
/// `]` and `;` need one escape per level. Filters that open their file via
/// FFmpeg's URL layer (subtitles) additionally need the `file:` protocol
/// prefix for colon-bearing paths; plain-IO filters (lut3d) must not get it.
pub fn escape_filter_path(path: &str, force_file_protocol: bool) -> String {
    let mut value = path.to_owned();
    if force_file_protocol && value.contains(':') { value = format!("file:{value}"); }
    let level_two = value.replace('\\', "\\\\").replace(':', "\\:").replace('\'', "\\'");
    let mut escaped = String::with_capacity(level_two.len() + 8);
    for character in level_two.chars() {
        if matches!(character, '\\' | '\'' | ',' | '[' | ']' | ';') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

/// True when a color conversion must run and the probed source color tags
/// are incomplete. FFmpeg's input color options never reach the filter graph,
/// so the chain instead starts with a `setparams` filter that tags the frames
/// with the mode's standard input (zscale refuses unknown colorimetry with
/// "no path between colorspaces").
fn color_conversion_needed(o: &EncodeOptions) -> bool {
    if !(o.hdr_to_sdr || o.convert_color_space != 0) { return false; }
    o.source_color_primaries.trim().is_empty()
        || o.source_color_transfer.trim().is_empty()
        || o.source_color_matrix.trim().is_empty()
}

/// Build the FFmpeg image-sequence pattern (frame_%06d.png style) from one
/// numbered frame path, replacing the trailing digit run in the file stem.
pub fn sequence_pattern(frame: &Path) -> Option<PathBuf> {
    let file = frame.file_name()?.to_str()?;
    let dot = file.rfind('.').filter(|&index| index > 0)?;
    let (stem, extension) = (&file[..dot], &file[dot..]);
    let digits = stem.len() - stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || digits > 9 || digits == stem.len() { return None; }
    Some(frame.with_file_name(format!(
        "{}%0{digits}d{}", &stem[..stem.len() - digits], extension)))
}

/// Build the filter_complex that overlays the watermark: the regular filter
/// chain feeds a labeled [base], the image scales to a share of the output
/// width, and overlay places it at the chosen position with an optional
/// alpha blend. The mark always sits above every other filter, including
/// burned subtitles.
fn watermark_graph(
    o: &EncodeOptions, watermark: &Path, video_filters: &[String],
) -> Result<String, String> {
    if !watermark.is_file() {
        return Err(format!("Watermark file does not exist: {}", watermark.display()));
    }
    let path = fs::canonicalize(watermark).unwrap_or_else(|_| watermark.to_owned());
    let mut source = format!("movie=filename={}",
        escape_filter_path(&path.to_string_lossy(), true));
    let effective_width = if o.target_width > 0 { o.target_width }
        else { o.source_video_width };
    if effective_width > 0 {
        let width = effective_width * u32::from(o.watermark_scale_percent) / 100;
        if width == 0 {
            return Err("Watermark scale is too small for this output width".into());
        }
        source.push_str(&format!(",scale={width}:-1"));
    }
    if o.watermark_opacity < 100 {
        source.push_str(&format!(",format=rgba,colorchannelmixer=aa={:.3}",
            f32::from(o.watermark_opacity) / 100.0));
    }
    let (x, y) = watermark_position_expressions(o.watermark_position);
    let mut graph = String::from("[0:v]");
    if video_filters.is_empty() { graph.push_str("null"); }
    else { graph.push_str(&video_filters.join(",")); }
    graph.push_str("[base];");
    graph.push_str(&source);
    graph.push_str("[wm];[base][wm]overlay=");
    graph.push_str(x);
    graph.push(':');
    graph.push_str(y);
    graph.push_str("[vout]");
    Ok(graph)
}

/// Overlay position expressions per grid cell (margin: 2% of the frame).
/// The overlay filter evaluates main_w/main_h/overlay_w/overlay_h itself.
fn watermark_position_expressions(position: u8) -> (&'static str, &'static str) {
    const H_MARGIN: &str = "main_w*0.02";
    const V_MARGIN: &str = "main_h*0.02";
    const CENTER_X: &str = "(main_w-overlay_w)/2";
    const RIGHT_X: &str = "main_w-overlay_w-main_w*0.02";
    const CENTER_Y: &str = "(main_h-overlay_h)/2";
    const BOTTOM_Y: &str = "main_h-overlay_h-main_h*0.02";
    match position {
        0 => (H_MARGIN, V_MARGIN),                  // top-left
        1 => (CENTER_X, V_MARGIN),                  // top-center
        2 => (RIGHT_X, V_MARGIN),                   // top-right
        3 => (H_MARGIN, CENTER_Y),                 // middle-left
        4 => (CENTER_X, CENTER_Y),                 // center
        5 => (RIGHT_X, CENTER_Y),                  // middle-right
        6 => (H_MARGIN, BOTTOM_Y),                 // bottom-left
        7 => (CENTER_X, BOTTOM_Y),                 // bottom-center
        _ => (RIGHT_X, BOTTOM_Y),                  // bottom-right
    }
}

/// Build the filter_complex for a multi-cut (EDL) export: one trimmed copy
/// of the selected streams per marked range, concatenated in order, then the
/// regular filter chains. Audio pairs with video per segment so A/V stays
/// aligned across cuts.
fn cut_ranges_graph(
    o: &EncodeOptions, video_filters: &[String], audio_filters: &[String],
) -> Result<String, String> {
    if o.cut_ranges.is_empty() { return Err("No marked clips to merge".into()); }
    let audio_enabled = o.preset.audio_only() || (o.preset.video() && o.audio_stream != -2);
    let mut graph = String::new();
    let mut video_labels: Vec<String> = Vec::new();
    let mut audio_labels: Vec<String> = Vec::new();
    for (index, &(start, end)) in o.cut_ranges.iter().enumerate() {
        if o.preset.video() {
            graph.push_str(&format!(
                "[0:v:{}]trim=start={:.3}:end={:.3},setpts=PTS-STARTPTS[v{index}];",
                o.video_stream, start, end));
            video_labels.push(format!("[v{index}]"));
        }
        if audio_enabled {
            graph.push_str(&format!(
                "[0:a:{}]atrim=start={:.3}:end={:.3},asetpts=PTS-STARTPTS[a{index}];",
                o.audio_stream.max(0), start, end));
            audio_labels.push(format!("[a{index}]"));
        }
    }
    if o.preset.video() && audio_enabled {
        for index in 0..o.cut_ranges.len() {
            graph.push_str(&video_labels[index]);
            graph.push_str(&audio_labels[index]);
        }
        graph.push_str(&format!("concat=n={}:v=1:a=1[vcut][acut];", o.cut_ranges.len()));
    } else if o.preset.video() {
        for label in &video_labels { graph.push_str(label); }
        graph.push_str(&format!("concat=n={}:v=1:a=0[vcut];", o.cut_ranges.len()));
    } else {
        for label in &audio_labels { graph.push_str(label); }
        graph.push_str(&format!("concat=n={}:v=0:a=1[acut];", o.cut_ranges.len()));
    }
    if o.preset.video() {
        graph.push_str("[vcut]");
        if video_filters.is_empty() { graph.push_str("null"); }
        else { graph.push_str(&video_filters.join(",")); }
        graph.push_str("[vout];");
    }
    if audio_enabled {
        graph.push_str("[acut]");
        if audio_filters.is_empty() { graph.push_str("anull"); }
        else { graph.push_str(&audio_filters.join(",")); }
        graph.push_str("[aout];");
    }
    Ok(graph.trim_end_matches(';').to_owned())
}

/// Build the `subtitles` video filter for burn-in: the external file when
/// selected, otherwise the embedded track `si` of the source. The renderer
/// style pins size, vertical margin and top/bottom alignment.
fn subtitles_filter(o: &EncodeOptions, input: &Path) -> Result<String, String> {
    let (file, stream) = match &o.external_subtitle {
        Some(external) => {
            if !external.is_file() {
                return Err(format!("External subtitle file does not exist: {}", external.display()));
            }
            (fs::canonicalize(external).unwrap_or_else(|_| external.to_owned()), None)
        }
        None => (fs::canonicalize(input).unwrap_or_else(|_| input.to_owned()),
            Some(o.subtitle_stream.max(0))),
    };
    let mut filter = format!("subtitles=filename={}",
        escape_subtitles_path(&file.to_string_lossy()));
    if let Some(stream) = stream {
        filter.push_str(&format!(":si={stream}"));
    }
    let mut style = Vec::new();
    if o.subtitle_burn_font_size > 0 {
        style.push(format!("Fontsize={}", o.subtitle_burn_font_size));
    }
    if o.subtitle_burn_margin > 0 {
        style.push(format!("MarginV={}", o.subtitle_burn_margin));
    }
    // ASS alignment numpad: 2 = bottom center, 6 = top center.
    style.push(if o.subtitle_burn_position_top { "Alignment=6" } else { "Alignment=2" }.to_owned());
    filter.push_str(&format!(":force_style='{}'", style.join(",")));
    Ok(filter)
}

/// Dump every attachment (fonts, cover art) stored in a Matroska source into
/// the working directory. The dedicated job creates a collision-safe folder
/// and runs this command from there.
pub fn build_attachment_args(input: &Path) -> Result<Vec<OsString>, String> {
    if !input.is_file() { return Err("Input does not exist".into()); }
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "error",
        "-nostats", "-n"].iter().map(|v| OsString::from(*v)).collect();
    // An empty attachment value makes FFmpeg keep each attachment's
    // original filename; a dummy null output is still required.
    args.extend([OsString::from("-dump_attachment:t"), OsString::from("")]);
    args.push(OsString::from("-i"));
    args.push(input.as_os_str().to_owned());
    args.extend(["-f", "null", "-"].iter().map(OsString::from));
    Ok(args)
}

/// FFmpeg args are kept as OS strings and never joined into a shell command.
/// The output argument must be a unique temporary path, not a user file.
/// Quote one command token for a POSIX shell: plain tokens pass through,
/// everything else is single-quoted with embedded quotes escaped the
/// standard ''' way.
fn shell_quote(token: &str) -> String {
    if !token.is_empty()
        && token.bytes().all(|byte| byte.is_ascii_alphanumeric()
            || b"-_=/.,:%+".contains(&byte)) {
        return token.to_owned();
    }
    format!("'{}'", token.replace('\'', "'\\''"))
}

/// Rebuild the exact FFmpeg invocation for a job as one shell-ready
/// command line, so an export can be replicated in a script. Two-pass
/// jobs show their single-pass form.
pub fn ffmpeg_command_string(input: &Path, o: &EncodeOptions) -> Result<String, String> {
    let output = output_path(input, o)?;
    let args = build_args(input, &output, o)?;
    let mut line = shell_quote(&o.ffmpeg.to_string_lossy());
    for arg in &args {
        line.push(' ');
        line.push_str(&shell_quote(&arg.to_string_lossy()));
    }
    Ok(line)
}

/// (FFmpeg encoder, needs a target bitrate) for a video preset's audio track.
/// An explicit `AudioCodec` wins; `Auto` keeps the container-safe default
/// verified against the bundled FFmpeg: WebM refuses AAC, the MXF broadcast
/// wrappers refuse everything but PCM, MPEG program streams refuse AAC, ASF
/// prefers WMA and Ogg prefers Vorbis.
fn video_audio_selection(preset: Preset, codec: AudioCodec) -> (&'static str, bool) {
    if let Some(encoder) = codec.ffmpeg_encoder() {
        return (encoder, codec.is_lossy());
    }
    match preset {
        Preset::Vp8 | Preset::Vp9 => ("libopus", true),
        Preset::ProRes | Preset::Dnxhr | Preset::Dnxhd | Preset::AvcIntra
            | Preset::XdcamHd422 | Preset::XdcamHd35 | Preset::Xavc | Preset::XavcLongGop
            => ("pcm_s16le", false),
        Preset::Mpeg1 | Preset::Mpeg2 | Preset::Dvd => ("mp2", true),
        Preset::Wmv => ("wmav2", true),
        Preset::Theora => ("libvorbis", true),
        _ => ("aac", true),
    }
}

pub fn build_args(input: &Path, temp_output: &Path, o: &EncodeOptions) -> Result<Vec<OsString>, String> {
    build_args_with_loudness(input, temp_output, o, None)
}

pub fn build_args_with_loudness(
    input: &Path, temp_output: &Path, o: &EncodeOptions,
    measurement: Option<&LoudnessMeasure>,
) -> Result<Vec<OsString>, String> {
    validate_options(o)?;
    if !input.is_file() { return Err("Input does not exist".into()); }
    if input == temp_output { return Err("Input and output must differ".into()); }
    // Guard against an existing output that aliases the source through a
    // relative path or symlink. FFmpeg's -n is not a substitute for this check.
    if temp_output.exists() {
        let source = fs::canonicalize(input)
            .map_err(|error| format!("Cannot resolve input path: {error}"))?;
        let destination = fs::canonicalize(temp_output)
            .map_err(|error| format!("Cannot resolve output path: {error}"))?;
        if source == destination {
            return Err("Input and output resolve to the same file".into());
        }
        // Canonical paths differ for hard links even though both directory
        // entries refer to the same inode. Never feed that alias to FFmpeg.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let source_meta = fs::metadata(input)
                .map_err(|error| format!("Cannot inspect input: {error}"))?;
            let output_meta = fs::metadata(temp_output)
                .map_err(|error| format!("Cannot inspect output: {error}"))?;
            if source_meta.dev() == output_meta.dev()
                && source_meta.ino() == output_meta.ino()
            {
                return Err("Input and output refer to the same hard-linked file".into());
            }
        }
    }

    // The caller must supply a fresh temporary output. Refuse any existing
    // filesystem entry, including dangling symlinks, before starting FFmpeg.
    // The old equality checks above diagnose source aliases specifically.
    match fs::symlink_metadata(temp_output) {
        Ok(_) => return Err(format!(
            "Temporary output already exists: {}", temp_output.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(error) => return Err(format!(
            "Cannot inspect temporary output {}: {error}", temp_output.display())),
    }

    let loglevel = if o.preset.report() { "info" } else { "error" };
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", loglevel, "-nostats",
        "-stats_period", "0.25", "-progress", "pipe:1", "-n"]
        .iter().map(|v| OsString::from(*v)).collect();
    macro_rules! arg { ($value:expr) => { args.push(OsString::from(($value).to_string())) }; }
    // GPU decode acceleration: `-hwaccel` is an input option and must
    // precede the primary `-i`. Zero-copy filtering
    // (`-hwaccel_output_format`) is added only when both decoding and
    // filtering opt in; software-only filters may then fail with FFmpeg's
    // own error, which the encoding worker surfaces.
    let hwaccel = if o.preset.video() { o.gpu_decoding.hwaccel_name() } else { None };
    if let Some(name) = hwaccel {
        arg!("-hwaccel"); arg!(name);
        if o.gpu_filtering != GpuAccel::Auto {
            arg!("-hwaccel_output_format"); arg!(name);
        }
    }
    if o.image_sequence_import {
        let pattern = sequence_pattern(input).ok_or(
            "Image sequence import needs a numbered frame (e.g. frame_0001.png)")?;
        if o.sequence_framerate > 0 {
            arg!("-framerate"); arg!(&o.sequence_framerate.to_string());
        }
        arg!("-i"); args.push(pattern.as_os_str().to_owned());
    } else {
        arg!("-i"); args.push(input.as_os_str().to_owned());
    }
    // Optional secondary inputs. All shared trim options apply to every
    // input because -ss/-t are output-side in the argument stream.
    let mut audio_replacement_input: Option<u8> = None;
    let mut external_subtitle_input: Option<u8> = None;
    if let Some(replacement) = &o.audio_replacement {
        if !replacement.is_file() {
            return Err(format!("Replacement audio file does not exist: {}", replacement.display()));
        }
        arg!("-i"); args.push(replacement.as_os_str().to_owned());
        audio_replacement_input = Some(1);
    }
    // Burn-in renders the external file through the subtitles filter, so it
    // needs no separate input; only the mux path reads it as a stream.
    if let Some(external) = &o.external_subtitle {
        if !external.is_file() {
            return Err(format!("External subtitle file does not exist: {}", external.display()));
        }
        if !o.subtitle_burn_in {
            arg!("-i"); args.push(external.as_os_str().to_owned());
            external_subtitle_input = Some(if audio_replacement_input.is_some() { 2 } else { 1 });
        }
    }
    // Always pass FFmpeg options as arguments, never through a command shell.
    if o.start_seconds > 0.0 {
        arg!("-ss"); arg!(&format!("{:.3}", o.start_seconds));
    }
    if o.end_seconds > 0.0 {
        arg!("-t"); arg!(&format!("{:.3}", o.end_seconds - o.start_seconds));
    }
    // Timestamp rate mode applies to encodes and stream copies alike;
    // validation only lets it through for video-capable functions.
    if o.fps_mode == 1 { arg!("-fps_mode"); arg!("cfr"); }
    if o.fps_mode == 2 { arg!("-fps_mode"); arg!("vfr"); }
    match o.preset {
        Preset::BlackDetect | Preset::FreezeDetect => {
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            // The minimum event length defaults to 0.5 s; the noise floor
            // defaults to -60 dB for frozen frames.
            let duration = if o.detection_min_duration > 0.0 {
                format!("{:.3}", o.detection_min_duration)
            } else { "0.500".into() };
            arg!("-vf"); arg!(if o.preset == Preset::BlackDetect {
                let pixels = if o.black_pixel_threshold > 0 {
                    format!("{:.2}", f32::from(o.black_pixel_threshold) / 100.0)
                } else { "0.10".into() };
                format!("blackdetect=d={duration}:pix_th={pixels}")
            } else {
                let noise = if o.detection_threshold_db != 0.0 {
                    format!("{:.1}", o.detection_threshold_db)
                } else { "-60.0".into() };
                format!("freezedetect=n={noise}dB:d={duration}")
            });
            for a in ["-an", "-sn", "-f", "null"] { arg!(a); }
        }
        Preset::SilenceDetect | Preset::LoudnessReport => {
            arg!("-map"); arg!(&format!("0:a:{}", o.audio_stream.max(0)));
            arg!("-af"); arg!(if o.preset == Preset::SilenceDetect {
                // The silence noise floor defaults to -50 dB.
                let noise = if o.detection_threshold_db != 0.0 {
                    format!("{:.1}", o.detection_threshold_db)
                } else { "-50.0".into() };
                let duration = if o.detection_min_duration > 0.0 {
                    format!("{:.3}", o.detection_min_duration)
                } else { "0.500".into() };
                format!("silencedetect=n={noise}dB:d={duration}")
            } else { "ebur128=peak=true".to_owned() });
            for a in ["-vn", "-sn", "-f", "null"] { arg!(a); }
        }
        Preset::RemuxMkv => {
            // Preserve all streams (including subtitles, chapters, attachments and metadata).
            for a in ["-map", "0", "-c", "copy", "-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
            // Extra attachments (typically fonts for ASS subtitles) join the
            // new container with an explicit mimetype per stream.
            for (index, attachment) in o.attachment_paths.iter().enumerate() {
                if !attachment.is_file() {
                    return Err(format!("Attachment file does not exist: {}", attachment.display()));
                }
                arg!("-attach"); args.push(attachment.as_os_str().to_owned());
                let mimetype = match attachment.extension().and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase).as_deref() {
                    Some("ttf") => "application/x-truetype-font",
                    Some("otf") => "application/vnd.ms-opentype",
                    _ => "application/octet-stream",
                };
                arg!(&format!("-metadata:s:t:{index}")); arg!(&format!("mimetype={mimetype}"));
            }
        }
        Preset::RemuxMp4 => {
            // MP4 cannot contain every data/subtitle codec; copy A/V streams only.
            for a in ["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-map_metadata", "0", "-map_chapters", "0", "-movflags", "+faststart"] { arg!(a); }
        }
        Preset::RemuxMov => {
            // QuickTime accepts the common A/V codecs; copy A/V streams only.
            for a in ["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
        }
        Preset::VideoOnly => {
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            for a in ["-c:v", "copy", "-an", "-sn", "-dn"] { arg!(a); }
        }
        Preset::Rewrap => {
            // Shutter's Rewrap: change container, copy every stream. An
            // explicit audio codec override re-encodes only the audio track.
            arg!("-map"); arg!("0");
            match o.audio_codec {
                AudioCodec::Copy | AudioCodec::Auto => {
                    for a in ["-c", "copy", "-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
                },
                AudioCodec::None => {
                    for a in ["-c", "copy", "-map_metadata", "0", "-map_chapters", "0", "-an"] { arg!(a); }
                },
                codec => {
                    let encoder = codec.ffmpeg_encoder().unwrap_or("aac");
                    arg!("-c:v"); arg!("copy");
                    arg!("-c:s"); arg!("copy");
                    arg!("-c:a"); arg!(encoder);
                    if encoder == "truehd" { arg!("-strict"); arg!("-2"); }
                    if codec.is_lossy() { arg!("-b:a"); arg!(&format!("{}k", o.audio_bitrate_kbps)); }
                    for a in ["-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
                },
            }
        }
        Preset::Cut => {
            // Shutter's Cut: copy every stream unchanged (-c copy), like
            // Rewrap's copy path. The shared -ss/-t trim args above still
            // apply, but copied streams can only be cut on keyframes (see
            // the catalog hover text).
            for a in ["-map", "0", "-c", "copy", "-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
        }
        Preset::Conform => {
            // Shutter conforms FPS by scaling the input timestamps (-itsscale)
            // and time-stretching the audio. The scale factor needs the source
            // frame rate, which EncodeOptions does not carry, so an explicit
            // target rate is refused instead of exporting the wrong speed;
            // without one this is a lossless container pass-through.
            if o.frame_rate != 0 || o.frame_rate_numerator != 0 {
                return Err("Conform needs the source frame rate to compute the timestamp scale, which this build does not probe; leave the frame rate on the source value".into());
            }
            for a in ["-map", "0", "-c", "copy", "-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
        }
        Preset::ReplaceAudio => {
            // Shutter's Replace audio: the video stream is copied untouched and
            // the replacement file's audio is re-encoded into the output.
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            match o.audio_codec {
                AudioCodec::None => { arg!("-an"); },
                AudioCodec::Copy => {
                    arg!("-map"); arg!(&format!("1:a:{}", o.audio_stream.max(0)));
                    arg!("-c:a"); arg!("copy");
                },
                codec => {
                    arg!("-map"); arg!(&format!("1:a:{}", o.audio_stream.max(0)));
                    let (encoder, lossy) = match codec.ffmpeg_encoder() {
                        Some(encoder) => (encoder, codec.is_lossy()),
                        None => ("aac", true),
                    };
                    arg!("-c:a"); arg!(encoder);
                    if encoder == "truehd" { arg!("-strict"); arg!("-2"); }
                    if lossy { arg!("-b:a"); arg!(&format!("{}k", o.audio_bitrate_kbps)); }
                    if o.audio_mix_secondary_stream < 0 && o.cut_ranges.is_empty() {
                        let filters = audio_filters(o, measurement)?;
                        if !filters.is_empty() { arg!("-af"); arg!(&filters.join(",")); }
                    }
                },
            }
            arg!("-map"); arg!("0:s?");
            arg!("-c:v"); arg!("copy");
            arg!("-c:s"); arg!("copy");
            for a in ["-map_metadata", "0", "-map_chapters", "0"] { arg!(a); }
        }
        Preset::ExtractSrt | Preset::ExtractAss => {
            let stream = o.subtitle_stream.max(0);
            arg!("-map"); arg!(&format!("0:s:{stream}"));
            arg!("-c:s"); arg!(if o.preset == Preset::ExtractSrt { "srt" } else { "ass" });
            arg!("-f"); arg!(if o.preset == Preset::ExtractSrt { "srt" } else { "ass" });
        }
        Preset::PngStill | Preset::JpegStill => {
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            arg!("-frames:v"); arg!("1");
            arg!("-an"); arg!("-sn");
            arg!("-c:v"); arg!(if o.preset == Preset::PngStill { "png" } else { "mjpeg" });
            if o.preset == Preset::JpegStill { arg!("-q:v"); arg!("2"); }
            if o.strip_metadata { arg!("-map_metadata"); arg!("-1"); }
        }
        Preset::FrameMd5 => {
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            arg!("-f"); arg!("framemd5");
        }
        preset if preset.audio_only() => {
            if o.audio_stream == -2 { return Err("An audio stream is required for audio extraction".into()); }
            if !o.cut_ranges.is_empty() {
                let filters = audio_filters(o, measurement)?;
                arg!("-filter_complex");
                arg!(&cut_ranges_graph(o, &[], &filters)?);
                arg!("-map"); arg!("[aout]");
            } else if o.audio_mix_secondary_stream >= 0 {
                arg!("-filter_complex"); arg!(&mixed_audio_filter_graph(o)?);
                arg!("-map"); arg!("[mixed_audio]");
            } else {
                arg!("-map"); arg!(&format!("0:a:{}", o.audio_stream.max(0)));
            }
            for a in ["-vn", "-sn", "-dn"] { arg!(a); }
            match preset {
                Preset::Wav | Preset::SplitAudio => { arg!("-c:a"); arg!("pcm_s24le"); }
                Preset::Aiff => { arg!("-c:a"); arg!("pcm_s24be"); }
                Preset::Flac => { arg!("-c:a"); arg!("flac"); }
                Preset::Alac => { arg!("-c:a"); arg!("alac"); }
                Preset::Mp3 => { arg!("-c:a"); arg!("libmp3lame"); }
                Preset::Aac => { arg!("-c:a"); arg!("aac"); }
                Preset::Ac3 => { arg!("-c:a"); arg!("ac3"); }
                Preset::Opus => { arg!("-c:a"); arg!("libopus"); }
                Preset::Vorbis => { arg!("-c:a"); arg!("libvorbis"); }
                Preset::Eac3 => { arg!("-c:a"); arg!("eac3"); }
                Preset::TrueHd => { arg!("-c:a"); arg!("truehd"); arg!("-strict"); arg!("-2"); }
                _ => unreachable!(),
            }
            if matches!(preset, Preset::Mp3 | Preset::Aac | Preset::Ac3 | Preset::Opus
                | Preset::Vorbis | Preset::Eac3) {
                arg!("-b:a"); arg!(&format!("{}k", o.audio_bitrate_kbps));
            }
            if o.audio_mix_secondary_stream < 0 && o.cut_ranges.is_empty() {
                let filters = audio_filters(o, measurement)?;
                if !filters.is_empty() { arg!("-af"); arg!(&filters.join(",")); }
            }
            // The pan filter already fixed the output layout when remixing.
            if o.audio_channels != 0 && !remix_needed(o) { arg!("-ac"); arg!(&o.audio_channels.to_string()); }
            if o.audio_sample_rate != 0 { arg!("-ar"); arg!(&o.audio_sample_rate.to_string()); }
        }
        Preset::ExtractAttachments => {
            // The attachment extractor writes loose files into a folder; it
            // has no single-output command by design.
            return Err("Attachment extraction uses its own folder command, not build_args".into());
        }
        preset => {
            if !o.cut_ranges.is_empty() {
                // Merged clip export: maps come from the filter graph.
                arg!("-map"); arg!("[vout]");
                if o.audio_stream != -2 { arg!("-map"); arg!("[aout]"); }
            } else {
            if o.watermark.is_some() {
                // Watermark export: video comes from the overlay graph.
                arg!("-map"); arg!("[vout]");
            } else {
            arg!("-map"); arg!(&format!("0:v:{}", o.video_stream));
            }
            if o.audio_replacement.is_some() {
                arg!("-map"); arg!(&format!("1:a:{}", o.audio_stream.max(0)));
            } else if o.audio_mix_secondary_stream >= 0 {
                arg!("-filter_complex"); arg!(&mixed_audio_filter_graph(o)?);
                arg!("-map"); arg!("[mixed_audio]");
            } else {
                match o.audio_stream {
                    -2 => {},
                    -1 => { arg!("-map"); arg!("0:a?"); },
                    index => { arg!("-map"); arg!(&format!("0:a:{index}")); }
                }
            }
            let subtitle_muted = o.subtitle_burn_in;
            if let Some(index) = external_subtitle_input {
                // An external subtitle replaces the embedded choice when muxing.
                arg!("-map"); arg!(&format!("{index}:s:0"));
                arg!("-c:s"); arg!(if matches!(preset, Preset::Vp8 | Preset::Vp9) { "webvtt" }
                    else if matches!(preset, Preset::H264 | Preset::H265 | Preset::H266 | Preset::ProRes
                        | Preset::Dnxhd | Preset::Dnxhr | Preset::CineForm | Preset::Hap
                        | Preset::QtAnimation | Preset::Uncompressed | Preset::Mjpeg | Preset::Dv) { "mov_text" }
                    else { "srt" });
            } else if o.subtitle_stream >= 0 && !subtitle_muted {
                arg!("-map"); arg!(&format!("0:s:{}", o.subtitle_stream));
                arg!("-c:s"); arg!(if matches!(preset, Preset::Vp8 | Preset::Vp9) { "webvtt" }
                    else if matches!(preset, Preset::H264 | Preset::H265 | Preset::H266 | Preset::ProRes
                        | Preset::Dnxhd | Preset::Dnxhr | Preset::CineForm | Preset::Hap
                        | Preset::QtAnimation | Preset::Uncompressed | Preset::Mjpeg | Preset::Dv) { "mov_text" }
                    else { "srt" });
            }
            // Tag the muxed subtitle stream (the only one, at s:s:0).
            if external_subtitle_input.is_some() || (o.subtitle_stream >= 0 && !subtitle_muted) {
                if !o.subtitle_language.is_empty() {
                    arg!("-metadata:s:s:0"); arg!(&format!("language={}", o.subtitle_language));
                }
                if !o.subtitle_title.is_empty() {
                    arg!("-metadata:s:s:0"); arg!(&format!("title={}", o.subtitle_title));
                }
            }
            // Track metadata editor: title the encoded video stream and
            // tag the single encoded audio stream.
            if !o.video_track_title.is_empty() {
                arg!("-metadata:s:v:0"); arg!(&format!("title={}", o.video_track_title));
            }
            if o.audio_stream != -2 {
                if !o.audio_track_language.is_empty() {
                    arg!("-metadata:s:a:0"); arg!(&format!("language={}", o.audio_track_language));
                }
                if !o.audio_track_title.is_empty() {
                    arg!("-metadata:s:a:0"); arg!(&format!("title={}", o.audio_track_title));
                }
            }
            }
            let bitrate = o.use_video_bitrate;
            match preset {
                Preset::H264 | Preset::H265 if o.hardware_encoder != HardwareEncoder::Software => {
                    let codec = o.hardware_encoder.codec(preset).ok_or("Unsupported hardware codec")?;
                    arg!("-c:v"); arg!(codec);
                    if o.hardware_encoder == HardwareEncoder::Nvenc {
                        // Map the shared speed setting to NVENC's actual P1-P7 presets.
                        arg!("-preset"); arg!(["p1", "p4", "p7"][o.encoder_speed as usize]);
                    } else if o.hardware_encoder == HardwareEncoder::Amf {
                        // Both h264_amf and hevc_amf implement these quality presets.
                        arg!("-quality"); arg!(["speed", "balanced", "quality"][o.encoder_speed as usize]);
                    }
                    if bitrate {
                        if o.hardware_encoder == HardwareEncoder::Amf { arg!("-rc"); arg!("vbr_peak"); }
                        if o.hardware_encoder == HardwareEncoder::Nvenc {
                            // NVENC VBR target bitrate requires an explicit RC mode
                            // to avoid inheriting driver-dependent defaults.
                            arg!("-rc"); arg!("vbr");
                        }
                        arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps));
                    } else {
                        match o.hardware_encoder {
                            HardwareEncoder::Nvenc => {
                                arg!("-rc"); arg!("vbr"); arg!("-cq"); arg!(&o.quality.to_string());
                                arg!("-b:v"); arg!("0");
                            }
                            HardwareEncoder::Qsv => { arg!("-global_quality"); arg!(&o.quality.to_string()); }
                            HardwareEncoder::Amf => {
                                arg!("-rc"); arg!("cqp");
                                arg!("-qp_i"); arg!(&o.quality.to_string());
                                arg!("-qp_p"); arg!(&o.quality.to_string());
                            }
                            HardwareEncoder::VideoToolbox => {
                                return Err("VideoToolbox requires explicit target bitrate".into());
                            }
                            HardwareEncoder::Software => unreachable!(),
                        }
                    }
                }
                Preset::H264 | Preset::H265 => {
                    arg!("-c:v"); arg!(if preset == Preset::H264 { "libx264" } else { "libx265" });
                    arg!("-preset"); arg!(["fast", "medium", "slow"][o.encoder_speed as usize]);
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else { arg!("-crf"); arg!(&o.quality.to_string()); }
                }
                Preset::Av1 => {
                    arg!("-c:v"); arg!("libsvtav1");
                    arg!("-preset"); arg!(["10", "6", "4"][o.encoder_speed as usize]);
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else { arg!("-crf"); arg!(&o.quality.to_string()); }
                }
                Preset::Vp9 => {
                    arg!("-c:v"); arg!("libvpx-vp9");
                    // VP9 Profile 2 is required for 10-bit 4:2:0 output.
                    if o.output_bit_depth == 10 { arg!("-profile:v"); arg!("2"); }
                    arg!("-deadline"); arg!("good");
                    arg!("-cpu-used"); arg!(["4", "2", "1"][o.encoder_speed as usize]);
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else {
                        arg!("-b:v"); arg!("0"); arg!("-crf"); arg!(&o.quality.to_string());
                    }
                }
                Preset::H266 => {
                    // libvvenc (VVC). Shutter forces 10-bit output for VVC;
                    // the quality slider maps onto VVC's CRF control.
                    arg!("-c:v"); arg!("libvvenc");
                    arg!("-pix_fmt"); arg!("yuv420p10le");
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else { arg!("-crf"); arg!(&o.quality.to_string()); }
                }
                Preset::Vp8 => {
                    arg!("-c:v"); arg!("libvpx");
                    arg!("-row-mt"); arg!("1");
                    arg!("-deadline"); arg!("good");
                    arg!("-cpu-used"); arg!(["4", "2", "1"][o.encoder_speed as usize]);
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else {
                        arg!("-b:v"); arg!("0"); arg!("-crf"); arg!(&o.quality.to_string());
                    }
                }
                Preset::Mpeg1 | Preset::Mpeg2 | Preset::Mjpeg | Preset::Theora
                    | Preset::Wmv | Preset::Xvid => {
                    let encoder = match preset {
                        Preset::Mpeg1 => "mpeg1video",
                        Preset::Mpeg2 => "mpeg2video",
                        Preset::Mjpeg => "mjpeg",
                        Preset::Theora => "libtheora",
                        Preset::Wmv => "wmv2",
                        _ => "libxvid",
                    };
                    arg!("-c:v"); arg!(encoder);
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else {
                        // These codecs have no CRF; map the shared 0-51 quality
                        // slider onto their inverse 1-31 quantizer scale.
                        let quant = 1 + u32::from(51 - o.quality.min(51)) * 30 / 51;
                        arg!("-q:v"); arg!(quant.to_string());
                    }
                }
                Preset::Dnxhd => {
                    // DNxHD is 8-bit 4:2:2 only and its bitrate is a fixed
                    // profile value (target bitrate validated as mandatory).
                    arg!("-c:v"); arg!("dnxhd");
                    arg!("-pix_fmt"); arg!("yuv422p");
                    arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps));
                }
                Preset::CineForm => {
                    // GoPro CineForm HD; quality stays at the encoder default.
                    arg!("-c:v"); arg!("cfhd");
                    arg!("-pix_fmt"); arg!("yuv422p10");
                }
                Preset::Hap => {
                    arg!("-c:v"); arg!("hap");
                    arg!("-chunks"); arg!("4");
                }
                Preset::QtAnimation => { arg!("-c:v"); arg!("qtrle"); }
                Preset::Uncompressed => {
                    // Shutter's default uncompressed YUV layout (8-bit 4:2:2).
                    arg!("-c:v"); arg!("rawvideo");
                    arg!("-pix_fmt"); arg!("uyvy422");
                    arg!("-vtag"); arg!("2vuy");
                }
                Preset::Ffv1 => {
                    // Lossless; Shutter pins FFV1 level 3.
                    arg!("-c:v"); arg!("ffv1");
                    arg!("-level"); arg!("3");
                }
                Preset::AvcIntra => {
                    // AVC-Intra Class 100 via FFmpeg's libx264 AVC-Intra mode;
                    // Shutter's exact professional argument set.
                    arg!("-shortest");
                    arg!("-c:v"); arg!("libx264");
                    arg!("-coder"); arg!("0");
                    arg!("-g"); arg!("1");
                    arg!("-b:v"); arg!("100M");
                    arg!("-tune"); arg!("psnr");
                    arg!("-preset"); arg!("veryslow");
                    arg!("-fps_mode"); arg!("cfr");
                    arg!("-color_range"); arg!("2");
                    arg!("-avcintra-class"); arg!("100");
                    arg!("-me_method"); arg!("hex");
                    arg!("-subq"); arg!("5");
                    arg!("-cmp"); arg!("chroma");
                    arg!("-pix_fmt"); arg!("yuv422p10le");
                }
                Preset::XdcamHd422 | Preset::XdcamHd35 => {
                    // XDCAM: MPEG-2 at the fixed 50/35 Mbit/s broadcast rates,
                    // Shutter's exact argument set (HD422 is 4:2:2, HD 35 4:2:0).
                    let is_422 = preset == Preset::XdcamHd422;
                    let rate = if is_422 { "50000k" } else { "35000k" };
                    arg!("-c:v"); arg!("mpeg2video");
                    arg!("-g"); arg!("12");
                    arg!("-pix_fmt"); arg!(if is_422 { "yuv422p" } else { "yuv420p" });
                    arg!("-color_range"); arg!("1");
                    arg!("-non_linear_quant"); arg!("1");
                    arg!("-dc"); arg!("10");
                    arg!("-intra_vlc"); arg!("1");
                    arg!("-q:v"); arg!("2");
                    arg!("-qmin"); arg!("2");
                    arg!("-qmax"); arg!("12");
                    arg!("-lmin"); arg!("1*QP2LAMBDA");
                    arg!("-rc_max_vbv_use"); arg!("1");
                    arg!("-rc_min_vbv_use"); arg!("1");
                    arg!("-b:v"); arg!(rate);
                    arg!("-minrate"); arg!(rate);
                    arg!("-maxrate"); arg!(rate);
                    arg!("-bufsize"); arg!("17825792");
                    arg!("-rc_init_occupancy"); arg!("17825792");
                    arg!("-sc_threshold"); arg!("1000000000");
                    arg!("-bf"); arg!("2");
                }
                Preset::Bluray => {
                    // Blu-ray AVC (Shutter's default branch): HRD-constrained
                    // libx264 with the bluray-compat parameter set.
                    arg!("-c:v"); arg!("libx264");
                    arg!("-pix_fmt"); arg!("yuv420p");
                    arg!("-level"); arg!("4.1");
                    arg!("-tune"); arg!("film");
                    let keyint = if o.keyframe_interval > 0 { o.keyframe_interval } else { 60 };
                    let maxrate = if o.max_video_bitrate_kbps > 0 { o.max_video_bitrate_kbps } else { 40_000 };
                    arg!("-x264-params");
                    arg!(&format!("bluray-compat=1:force-cfr=1:weightp=0:bframes=3:ref=3:nal-hrd=vbr:vbv-maxrate={maxrate}:vbv-bufsize=30000:keyint={keyint}:b-pyramid=strict:slices=4:aud=1:colorprim=bt709:transfer=bt709:colormatrix=bt709"));
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else { arg!("-crf"); arg!(&o.quality.to_string()); }
                }
                Preset::Dvd => {
                    // DVD-Video MPEG-2 at NTSC resolution (Shutter picks PAL for
                    // 25 fps sources, which needs the source frame rate); the
                    // shared filter chain forces the 720x480 frame size.
                    arg!("-c:v"); arg!("mpeg2video");
                    arg!("-aspect"); arg!("16:9");
                    if bitrate { arg!("-b:v"); arg!(&format!("{}k", o.video_bitrate_kbps)); }
                    else { arg!("-b:v"); arg!("6000k"); }
                }
                Preset::Dv => {
                    // DV: fixed 25 Mbit/s NTSC profile; the shared filter chain
                    // forces the 720x480 DV frame size (Shutter picks PAL for
                    // 25 fps sources, which needs the source frame rate).
                    arg!("-c:v"); arg!("dvvideo");
                    arg!("-b:v"); arg!("25000k");
                    arg!("-pix_fmt"); arg!("yuv411p");
                    arg!("-aspect"); arg!("16:9");
                }
                Preset::Xavc => {
                    // XAVC Intra: all-intra 4:2:2 10-bit at a fixed bitrate with
                    // the x264 filler for constant rate, Shutter's argument set.
                    let rate = if bitrate { o.video_bitrate_kbps } else { 50_000 };
                    arg!("-shortest");
                    arg!("-c:v"); arg!("libx264");
                    arg!("-me_method"); arg!("tesa");
                    arg!("-subq"); arg!("9");
                    arg!("-partitions"); arg!("all");
                    arg!("-direct-pred"); arg!("auto");
                    arg!("-psy"); arg!("0");
                    arg!("-b:v"); arg!(&format!("{rate}k"));
                    arg!("-bufsize"); arg!(&format!("{rate}k"));
                    arg!("-level"); arg!("5.1");
                    arg!("-g"); arg!("0");
                    arg!("-keyint_min"); arg!("0");
                    arg!("-x264-params"); arg!("filler=1:force-cfr=1");
                    arg!("-preset"); arg!("superfast");
                    arg!("-tune"); arg!("fastdecode");
                    arg!("-pix_fmt"); arg!("yuv422p10le");
                }
                Preset::XavcLongGop => {
                    // XAVC Long GOP: High profile H.264 with the filler,
                    // Shutter's argument set.
                    let rate = if bitrate { o.video_bitrate_kbps } else { 50_000 };
                    arg!("-shortest");
                    arg!("-c:v"); arg!("libx264");
                    arg!("-preset"); arg!(["fast", "medium", "slow"][o.encoder_speed as usize]);
                    arg!("-profile:v"); arg!("high");
                    arg!("-level"); arg!("4.2");
                    arg!("-b:v"); arg!(&format!("{rate}k"));
                    arg!("-maxrate"); arg!(&format!("{rate}k"));
                    arg!("-bufsize"); arg!(&format!("{}", rate / 2));
                    arg!("-g"); arg!("12");
                    arg!("-bf"); arg!("2");
                    arg!("-x264-params"); arg!("filler=1:force-cfr=1");
                    arg!("-movflags"); arg!("+faststart");
                    arg!("-pix_fmt"); arg!("yuv420p");
                }
                Preset::ProRes => { arg!("-c:v"); arg!("prores_ks"); arg!("-profile:v"); arg!("3"); arg!("-pix_fmt"); arg!("yuv422p10le"); }
                Preset::Dnxhr => { arg!("-c:v"); arg!("dnxhd"); arg!("-profile:v"); arg!("dnxhr_hq"); arg!("-pix_fmt"); arg!("yuv422p"); }
                // Image sequence exporters write full-range RGB frames;
                // JPEG keeps its classic full-range YUV layout.
                Preset::PngSequence => { arg!("-c:v"); arg!("png"); arg!("-pix_fmt"); arg!("rgb24"); }
                Preset::JpegSequence => { arg!("-c:v"); arg!("mjpeg"); arg!("-q:v"); arg!("2"); arg!("-pix_fmt"); arg!("yuvj420p"); }
                Preset::TiffSequence => { arg!("-c:v"); arg!("tiff"); arg!("-pix_fmt"); arg!("rgb24"); }
                _ => unreachable!(),
            }
            // Presets with a fixed GOP or rate-control policy (the intra
            // broadcast formats, DV, bluray-compat and DNxHD) keep their own.
            let fixed_gop = matches!(preset, Preset::AvcIntra | Preset::Xavc | Preset::XavcLongGop
                | Preset::Bluray | Preset::Dv | Preset::Dnxhd);
            if bitrate && o.max_video_bitrate_kbps > 0 && !fixed_gop {
                arg!("-maxrate"); arg!(&format!("{}k", o.max_video_bitrate_kbps));
                arg!("-bufsize"); arg!(&format!("{}k", o.max_video_bitrate_kbps * 2));
            }
            if o.encoder_threads > 0 { arg!("-threads:v"); arg!(&o.encoder_threads.to_string()); }
            if o.keyframe_interval > 0 && !fixed_gop { arg!("-g"); arg!(&o.keyframe_interval.to_string()); }
            // Video encoders can otherwise silently fall back to 8-bit output.
            // Professional ProRes already uses a fixed 10-bit 4:2:2 format.
            if o.output_bit_depth == 10 {
                arg!("-pix_fmt"); arg!("yuv420p10le");
            } else if o.output_bit_depth == 8 || matches!(preset, Preset::H264 | Preset::H265) {
                arg!("-pix_fmt"); arg!("yuv420p");
            }
            if let Some((primaries, trc, matrix)) = o.color_signal.ffmpeg_values() {
                arg!("-color_primaries"); arg!(primaries);
                arg!("-color_trc"); arg!(trc);
                arg!("-colorspace"); arg!(matrix);
                if preset == Preset::H265
                    && o.hardware_encoder == HardwareEncoder::Software {
                    // libx265 requires matching bitstream VUI as well as FFmpeg
                    // stream fields. Otherwise FFprobe may report unknown tags.
                    let (cp, ct, cm) = match o.color_signal {
                        ColorSignal::Bt709 => (1, 1, 1),
                        ColorSignal::Bt2020Pq => (9, 16, 9),
                        ColorSignal::Bt2020Hlg => (9, 18, 9),
                        ColorSignal::Automatic => unreachable!(),
                    };
                    let mut params = format!("colorprim={cp}:transfer={ct}:colormatrix={cm}");
                    if o.hdr_mastering && o.color_signal == ColorSignal::Bt2020Pq {
                        // BT.2020 PQ mastering display; luminance in units of
                        // 0.0001 cd/m², plus content light levels on request.
                        // x265's L() lists max then min luminance, both in
                        // units of 0.0001 cd/m² (0.0001 nits floor as min).
                        params.push_str(&format!(
                            ":master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L({},1)",
                            u32::from(o.hdr_mastering_peak) * 10000));
                        if o.hdr_max_cll > 0 || o.hdr_max_fall > 0 {
                            params.push_str(&format!(":max-cll={},{}",
                                o.hdr_max_cll, o.hdr_max_fall));
                        }
                    }
                    arg!("-x265-params");
                    arg!(&params);
                } else if preset == Preset::Av1 {
                    // libsvtav1 doesn't reliably embed primaries/transfer from
                    // generic FFmpeg color args. Set sequence header via SVT.
                    let (cp, ct, cm) = match o.color_signal {
                        ColorSignal::Bt709 => (1, 1, 1),
                        ColorSignal::Bt2020Pq => (9, 16, 9),
                        ColorSignal::Bt2020Hlg => (9, 18, 9),
                        ColorSignal::Automatic => unreachable!(),
                    };
                    arg!("-svtav1-params");
                    arg!(&format!("color-primaries={cp}:transfer-characteristics={ct}:matrix-coefficients={cm}"));
                }
            }
            // Conversions re-tag the output automatically: SDR bt709 for
            // tone mapping and BT.709/BT.2020 SDR for space conversion.
            if o.color_signal == ColorSignal::Automatic
                && (o.hdr_to_sdr || o.convert_color_space != 0) {
                let (primaries, matrix) = if o.convert_color_space == 2 { ("bt2020", "bt2020nc") }
                    else { ("bt709", "bt709") };
                arg!("-color_primaries"); arg!(primaries);
                arg!("-color_trc"); arg!("bt709");
                arg!("-colorspace"); arg!(matrix);
            }
            let mut video_filters: Vec<String> = Vec::new();
            if o.video_fade_in_seconds > 0.0 {
                video_filters.push(format!("fade=t=in:st=0:d={:.3}", o.video_fade_in_seconds));
            }
            if o.video_fade_out_seconds > 0.0 {
                video_filters.push(format!("fade=t=out:st={:.3}:d={:.3}",
                    (o.end_seconds - o.start_seconds - o.video_fade_out_seconds as f64).max(0.0), o.video_fade_out_seconds));
            }
            if o.deinterlace { video_filters.push("yadif=mode=send_frame:parity=auto:deint=all".into()); }
            if o.broadcast_video_limiter {
                // FFmpeg's limiter works on the CURRENT filter pixel depth,
                // not the encoded output depth. Convert first, or the 10-bit
                // limits could be applied to an 8-bit source (crushing it).
                let format = if matches!(preset, Preset::ProRes | Preset::AvcIntra | Preset::CineForm | Preset::Xavc) { "yuv422p10le" }
                    else if matches!(preset, Preset::Dnxhr | Preset::Dnxhd | Preset::XdcamHd422) { "yuv422p" }
                    else if o.output_bit_depth == 10 { "yuv420p10le" }
                    else { "yuv420p" };
                video_filters.push(format!("format={format}"));
                if format.ends_with("10le") {
                    video_filters.push("limiter=min=64:max=940".into());
                } else {
                    video_filters.push("limiter=min=16:max=235".into());
                }
            }
            if o.denoise { video_filters.push("hqdn3d=1.5:1.5:6:6".into()); }
            if o.video_nlmeans_strength > 0 {
                let r = if o.video_nlmeans_strength >= 8 { 6 }
                    else if o.video_nlmeans_strength >= 4 { 4 } else { 2 };
                video_filters.push(format!("nlmeans=s={}:p=3:r={r}:pc=0", o.video_nlmeans_strength));
            }
            // Color management runs before look adjustments: HDR→SDR tone
            // mapping or an explicit space conversion first, then the LUT.
            if o.hdr_to_sdr {
                let format = if o.output_bit_depth == 10 { "yuv420p10le" } else { "yuv420p" };
                let mut chain = String::new();
                if color_conversion_needed(o) {
                    let transfer = if o.source_color_transfer.trim()
                        .eq_ignore_ascii_case("arib-std-b67") { "arib-std-b67" } else { "smpte2084" };
                    chain.push_str(&format!(
                        "setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc,"));
                }
                chain.push_str(&format!(
                    "zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format={format}"));
                video_filters.push(chain);
            } else if o.convert_color_space != 0 {
                let format = if o.output_bit_depth == 10 { "yuv420p10le" } else { "yuv420p" };
                let (primaries, matrix) = if o.convert_color_space == 1 { ("bt709", "bt709") }
                    else { ("bt2020", "bt2020nc") };
                let mut chain = String::new();
                if color_conversion_needed(o) {
                    chain.push_str("setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709,");
                }
                chain.push_str(&format!(
                    "zscale=p={primaries}:t=bt709:m={matrix}:r=tv,format={format}"));
                video_filters.push(chain);
            }
            if let Some(lut) = &o.lut {
                if !lut.is_file() {
                    return Err(format!("LUT file does not exist: {}", lut.display()));
                }
                let path = fs::canonicalize(lut).unwrap_or_else(|_| lut.to_owned());
                video_filters.push(format!("lut3d={}",
                    escape_filter_path(&path.to_string_lossy(), false)));
            }
            if o.video_detail_amount != 0 {
                video_filters.push(format!("smartblur=1.0:{:.1}", -(o.video_detail_amount as f32) / 10.0));
            }
            if o.video_grain_amount >= 5 {
                video_filters.push(format!("noise=c0s={}:c1s=0:c2s=0:c3s=0:c0f=t+u",
                    o.video_grain_amount / 5));
            }
            if o.video_deflicker_amount > 0 {
                let frames = (128 * o.video_deflicker_amount as u32).div_ceil(100) + 1;
                video_filters.push(format!("deflicker=s={frames}"));
            }
            if o.crop_width > 0 {
                video_filters.push(format!("crop={}:{}:{}:{}", o.crop_width, o.crop_height, o.crop_x, o.crop_y));
            }
            match o.rotate_degrees {
                90 => video_filters.push("transpose=clock".into()),
                180 => video_filters.push("hflip,vflip".into()),
                270 => video_filters.push("transpose=cclock".into()),
                _ => {}
            }
            if o.flip_horizontal { video_filters.push("hflip".into()); }
            if o.flip_vertical { video_filters.push("vflip".into()); }
            if o.brightness != 0.0 || o.contrast != 1.0 || o.saturation != 1.0 || o.gamma != 1.0 {
                video_filters.push(format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}:gamma={:.3}",
                    o.brightness, o.contrast, o.saturation, o.gamma));
            }
            if o.target_width > 0 { video_filters.push(format!("scale={}:-2:flags=lanczos", o.target_width)); }
            if o.sharpen { video_filters.push("unsharp=5:5:1.0:5:5:0.0".into()); }
            // DV and DVD-Video are fixed-format wrappers and only accept their
            // NTSC 720x480 frame size; the scale runs last so it always wins.
            if matches!(preset, Preset::Dv | Preset::Dvd) {
                video_filters.push("scale=720:480".into());
            }
            let target_rate = if o.frame_rate_numerator > 0 {
                Some(format!("{}/{}", o.frame_rate_numerator, o.frame_rate_denominator))
            } else if o.frame_rate > 0 {
                Some(format!("{}", o.frame_rate))
            } else { None };
            if let Some(rate) = target_rate {
                if o.frame_interpolation {
                    // Motion-compensated interpolation instead of drop/dup.
                    video_filters.push(format!(
                        "minterpolate=fps={rate}:mi_mode=mci:mc_mode=aobmc:vsbmc=1"));
                } else {
                    video_filters.push(format!("fps={rate}"));
                }
            }
            // Burn subtitles last so rendered text matches the final frame
            // geometry after crop/rotate/scale and fps handling.
            if o.subtitle_burn_in {
                video_filters.push(subtitles_filter(o, input)?);
            }
            if !o.cut_ranges.is_empty() {
                let audio_chain = if o.audio_stream != -2 {
                    audio_filters(o, measurement)?
                } else { Vec::new() };
                arg!("-filter_complex");
                arg!(&cut_ranges_graph(o, &video_filters, &audio_chain)?);
            } else if let Some(watermark) = &o.watermark {
                arg!("-filter_complex");
                arg!(&watermark_graph(o, watermark, &video_filters)?);
            } else if !video_filters.is_empty() {
                arg!("-vf"); arg!(&video_filters.join(","));
            }
            if o.strip_metadata && matches!(preset,
                Preset::PngSequence | Preset::JpegSequence | Preset::TiffSequence) {
                arg!("-map_metadata"); arg!("-1");
            }
            if o.audio_stream != -2 {
                match o.audio_codec {
                    AudioCodec::None => { arg!("-an"); },
                    AudioCodec::Copy => { arg!("-c:a"); arg!("copy"); },
                    codec => {
                        let (encoder, lossy) = video_audio_selection(preset, codec);
                        arg!("-c:a"); arg!(encoder);
                        if encoder == "truehd" { arg!("-strict"); arg!("-2"); }
                        if lossy { arg!("-b:a"); arg!(&format!("{}k", o.audio_bitrate_kbps)); }
                        if o.audio_mix_secondary_stream < 0 && o.cut_ranges.is_empty() {
                            let filters = audio_filters(o, measurement)?;
                            if !filters.is_empty() { arg!("-af"); arg!(&filters.join(",")); }
                        }
                        // The pan filter already fixed the output layout when remixing.
                        if o.audio_channels != 0 && !remix_needed(o) { arg!("-ac"); arg!(&o.audio_channels.to_string()); }
                        if o.audio_sample_rate != 0 { arg!("-ar"); arg!(&o.audio_sample_rate.to_string()); }
                    },
                }
            }
            if matches!(preset, Preset::H264 | Preset::H265) && o.faststart {
                arg!("-movflags"); arg!("+faststart");
            }
        }
    }
    if o.preset.report() {
        // Null output forces full decoding/filter traversal; diagnostic lines are
        // collected from stderr into the output TXT after successful execution.
        arg!("-");
    } else {
        args.push(temp_output.as_os_str().to_owned());
    }
    Ok(args)
}

fn tag(preset: Preset) -> &'static str {
    match preset {
        Preset::H264 => "h264", Preset::H265 => "h265", Preset::H266 => "h266",
        Preset::Av1 => "av1", Preset::Vp8 => "vp8", Preset::Vp9 => "vp9",
        Preset::ProRes => "prores", Preset::Dnxhd => "dnxhd", Preset::Dnxhr => "dnxhr",
        Preset::CineForm => "cineform", Preset::Hap => "hap",
        Preset::QtAnimation => "qt_animation", Preset::Uncompressed => "uncompressed",
        Preset::Mpeg1 => "mpeg1", Preset::Mpeg2 => "mpeg2", Preset::Mjpeg => "mjpeg",
        Preset::Theora => "theora", Preset::Wmv => "wmv", Preset::Xvid => "xvid",
        Preset::Dv => "dv", Preset::Ffv1 => "ffv1",
        Preset::AvcIntra => "avcintra", Preset::XdcamHd422 => "xdcam_hd422",
        Preset::XdcamHd35 => "xdcam_hd35", Preset::Bluray => "bluray",
        Preset::Dvd => "dvd", Preset::Xavc => "xavc", Preset::XavcLongGop => "xavc_long_gop",
        Preset::Rewrap => "rewrap", Preset::Conform => "conform",
        Preset::ReplaceAudio => "replace_audio",
        Preset::Cut => "cut",
        // The legacy MKV remux keeps its own tag: the generalized Rewrap
        // above already claims "rewrap", and both presets write .mkv output,
        // so sharing the tag would collide on '{stem}_rewrap.mkv'.
        Preset::RemuxMkv => "rewrap_mkv", Preset::RemuxMp4 => "rewrap_mp4",
        Preset::RemuxMov => "rewrap_mov",
        Preset::VideoOnly => "video", Preset::PngStill => "still",
        Preset::JpegStill => "still", Preset::BlackDetect => "black_report",
        Preset::PngSequence => "png_seq", Preset::JpegSequence => "jpeg_seq",
        Preset::TiffSequence => "tiff_seq",
        Preset::FreezeDetect => "freeze_report", Preset::SilenceDetect => "silence_report",
        Preset::LoudnessReport => "loudness_report", Preset::ExtractSrt => "subtitles",
        Preset::ExtractAss => "subtitles", Preset::FrameMd5 => "checksums",
        Preset::SplitAudio => "split_audio", Preset::ExtractAttachments => "attachments",
        Preset::Wav => "wav", Preset::Aiff => "aiff", Preset::Flac => "flac",
        Preset::Alac => "alac", Preset::Mp3 => "mp3", Preset::Aac => "aac",
        Preset::Ac3 => "ac3", Preset::Opus => "opus", Preset::Vorbis => "vorbis",
        Preset::Eac3 => "eac3", Preset::TrueHd => "truehd",
    }
}

/// Collision-resistant relative names. Never overwrite an existing output.
pub fn output_path(input: &Path, o: &EncodeOptions) -> Result<PathBuf, String> {
    let parent = o.output_dir.as_deref().or_else(|| input.parent())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() { return Err(format!("Output directory does not exist: {}", parent.display())); }
    let stem = input.file_stem().and_then(|v| v.to_str()).unwrap_or("media");
    // Per-channel split exports must never collide with each other.
    let root = if o.audio_channel_extract != u8::MAX {
        format!("{stem}_{}_ch{}", tag(o.preset), o.audio_channel_extract + 1)
    } else if !o.cut_ranges.is_empty() {
        format!("{stem}_{}_cut", tag(o.preset))
    } else {
        format!("{stem}_{}", tag(o.preset))
    };
    let sequence = matches!(o.preset, Preset::PngSequence | Preset::JpegSequence
        | Preset::TiffSequence);
    for index in 0..100_000 {
        let suffix = if index == 0 { String::new() } else { format!("_{index}") };
        // Sequences export numbered frames: the reserved name is the printf
        // pattern, and the first frame it would write must also be free.
        let output = if sequence {
            parent.join(format!("{root}{suffix}_%06d.{}", o.preset.extension()))
        } else {
            parent.join(format!("{root}{suffix}.{}", o.preset.extension()))
        };
        // exists() follows symlinks, so a dangling symlink looks free even
        // though creating the output would collide with its directory entry.
        if output != input {
            match fs::symlink_metadata(&output) {
                Ok(_) => {},
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if sequence {
                        // FFmpeg's image2 muxer starts numbering at 1; the
                        // reserved first frame must not already exist either.
                        let first = parent.join(format!("{root}{suffix}_000001.{}",
                            o.preset.extension()));
                        if fs::symlink_metadata(&first).is_ok() { continue; }
                    }
                    return Ok(output);
                }
                Err(error) => return Err(format!(
                    "Cannot inspect output path {}: {error}", output.display())),
            }
        }
    }
    Err("Too many output name collisions".into())
}

struct ReservedTemp {
    path: PathBuf,
    lock: PathBuf,
}

impl Drop for ReservedTemp {
    fn drop(&mut self) {
        // A job that fails during argument preparation or FFmpeg startup may
        // leave a partial output. Ownership is limited to this reservation.
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(&self.lock);
    }
}

fn temporary_output(output: &Path, id: u64) -> Result<ReservedTemp, String> {
    let parent = output.parent().ok_or("Missing output parent")?;
    let stem = output.file_stem().and_then(|v| v.to_str()).unwrap_or("media");
    let ext = output.extension().and_then(|v| v.to_str()).unwrap_or("mkv");
    for n in 0..100_000 {
        // Include the process ID so a stale reservation from an earlier
        // application run does not block the same job ID indefinitely.
        let path = parent.join(format!(
            ".{stem}.rust-encoder-{}-{id}-{n}.partial.{ext}", std::process::id()
        ));
        match fs::symlink_metadata(&path) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let lock = path.with_extension(format!("{ext}.lock"));
                match OpenOptions::new().write(true).create_new(true).open(&lock) {
                    Ok(_) => {
                        // Recheck after claiming the lock: no preexisting output
                        // can be silently overwritten through a racing creator.
                        match fs::symlink_metadata(&path) {
                            Ok(_) => {
                                let _ = fs::remove_file(&lock);
                                continue;
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                                return Ok(ReservedTemp { path, lock });
                            }
                            Err(error) => {
                                let _ = fs::remove_file(&lock);
                                return Err(format!(
                                    "Cannot inspect reserved output {}: {error}", path.display()));
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => return Err(format!(
                        "Cannot reserve temporary output {}: {error}", path.display())),
                }
            },
            Err(error) => return Err(format!(
                "Cannot inspect temporary output path {}: {error}", path.display())),
        }
    }
    Err("Cannot find unused temporary output path".into())
}

/// Atomic no-clobber hard link where supported; otherwise exclusive create + copy.
/// If another job wins the original output name during encoding, retry
/// with a fresh suffix. Never replace an existing file, even across races.
fn finalize_with_retry(
    temp: &Path, input: &Path, options: &EncodeOptions, initial: &Path,
) -> Result<PathBuf, String> {
    let mut destination = initial.to_owned();
    for _ in 0..16 {
        match finalize_output(temp, &destination) {
            Ok(()) => return Ok(destination),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                destination = output_path(input, options)?;
            }
            Err(error) => return Err(format!(
                "Could not finalize output {}: {error}; intermediate file: {}",
                destination.display(), temp.display())),
        }
    }
    Err(format!(
        "Could not find an uncontended output filename after 16 attempts; intermediate file: {}",
        temp.display()))
}

fn finalize_output(temp: &Path, output: &Path) -> std::io::Result<()> {
    match fs::hard_link(temp, output) {
        Ok(()) => { let _ = fs::remove_file(temp); Ok(()) }
        Err(e) if output.exists() => Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("Output already exists: {e}"))),
        Err(_) => {
            let mut destination = OpenOptions::new().create_new(true).write(true).open(output)?;
            let result = (|| {
                let mut source = File::open(temp)?;
                std::io::copy(&mut source, &mut destination)?;
                destination.flush()?;
                destination.sync_all()
            })();
            drop(destination);
            if let Err(e) = result { let _ = fs::remove_file(output); return Err(e); }
            fs::remove_file(temp)?;
            Ok(())
        }
    }
}

#[derive(Default)]
struct ProgressFields { elapsed_sec: f64, speed: String }

fn parse_progress_line(line: &str, fields: &mut ProgressFields) -> bool {
    let Some((key, value)) = line.trim().split_once('=') else { return false };
    match key {
        "out_time_us" | "out_time_ms" => {
            if let Ok(v) = value.parse::<i64>() { fields.elapsed_sec = (v.max(0) as f64) / 1_000_000.0; }
        }
        "out_time" => {
            if let Some(seconds) = parse_timestamp(value) { fields.elapsed_sec = seconds; }
        }
        "speed" => fields.speed = value.to_owned(),
        "progress" => return true,
        _ => {}
    }
    false
}

fn parse_timestamp(value: &str) -> Option<f64> {
    let segments: Vec<_> = value.split(':').collect();
    if segments.len() != 3 { return None; }
    let hours = segments[0].parse::<u64>().ok()?;
    let minutes = segments[1].parse::<u64>().ok()?;
    let seconds = segments[2].parse::<f64>().ok()?;
    (minutes < 60 && seconds.is_finite() && (0.0..60.0).contains(&seconds))
        .then_some(hours as f64 * 3600.0 + minutes as f64 * 60.0 + seconds)
}

pub fn start_job(id: u64, input: PathBuf, options: EncodeOptions, tx: Sender<Event>, cancelled: Arc<AtomicBool>, stopped: Arc<AtomicBool>) {
    thread::spawn(move || {
        let result = run_job(id, &input, &options, &tx, &cancelled);
        if let Err(message) = result {
            let _ = tx.send(if cancelled.load(Ordering::SeqCst) { Event::Cancelled { id } } else { Event::Failed { id, message } });
        }
        stopped.store(true, Ordering::SeqCst);
    });
}

/// Create an isolated statistics directory with an exclusive mkdir, not a
/// reusable global passlog. Drop removes files even if a pass fails or is
/// cancelled; the final output remains untouched until both passes succeed.
struct PassLogDir(PathBuf);

impl PassLogDir {
    fn create(output: &Path, id: u64) -> Result<Self, String> {
        let parent = output.parent()
            .filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        let parent = fs::canonicalize(parent)
            .map_err(|error| format!("Cannot locate two-pass statistics parent: {error}"))?;
        for n in 0..1000 {
            let candidate = parent.join(format!(
                ".rust-encoder-pass-{}-{}-{n}", std::process::id(), id
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self(candidate)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
                Err(error) => return Err(format!("Cannot create pass directory: {error}")),
            }
        }
        Err("Cannot find an unused two-pass statistics directory".into())
    }

    fn prefix(&self) -> PathBuf { self.0.join("encode") }
}

impl Drop for PassLogDir {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

/// Real program loudness measured by pass one of accurate normalization.
/// These values drive the linear `loudnorm` application in pass two.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LoudnessMeasure {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
}

#[derive(serde::Deserialize)]
struct LoudnessJson {
    #[serde(rename = "input_i")] input_i: String,
    #[serde(rename = "input_tp")] input_tp: String,
    #[serde(rename = "input_lra")] input_lra: String,
    #[serde(rename = "input_thresh")] input_thresh: String,
    #[serde(rename = "target_offset")] target_offset: String,
}

/// Extract the loudnorm JSON object FFmpeg prints to stderr under
/// `print_format=json`. Values arrive as quoted strings with padding.
pub fn parse_loudness_measure(diagnostics: &[String]) -> Result<LoudnessMeasure, String> {
    let input_line = diagnostics.iter().position(|line| line.contains("\"input_i\""))
        .ok_or("FFmpeg did not report loudnorm measurements")?;
    let mut begin = input_line;
    while begin > 0 && !diagnostics[begin].contains('{') { begin -= 1; }
    if !diagnostics[begin].contains('{') {
        return Err("Loudness report is missing its JSON object".into());
    }
    let mut end = input_line;
    while end + 1 < diagnostics.len() && !diagnostics[end].contains('}') { end += 1; }
    if !diagnostics[end].contains('}') {
        return Err("Loudness report JSON object is incomplete".into());
    }
    let text = diagnostics[begin..=end].join("\n");
    // The opening '{' shares a line with FFmpeg's "[Parsed_loudnorm_0 @ …]"
    // prefix; serde needs the JSON object text only.
    let start = text.find('{').ok_or("Loudness report is missing its JSON object")?;
    let stop = text.rfind('}').map(|index| index + 1)
        .ok_or("Loudness report is missing its JSON object terminator")?;
    let parsed: LoudnessJson = serde_json::from_str(&text[start..stop])
        .map_err(|error| format!("Invalid loudness report: {error}"))?;
    let number = |raw: &str, field: &str| raw.trim().parse::<f64>()
        .map_err(|_| format!("Invalid loudness value for {field}: {raw}"));
    Ok(LoudnessMeasure {
        input_i: number(&parsed.input_i, "integrated loudness")?,
        input_tp: number(&parsed.input_tp, "true peak")?,
        input_lra: number(&parsed.input_lra, "loudness range")?,
        input_thresh: number(&parsed.input_thresh, "threshold")?,
        target_offset: number(&parsed.target_offset, "target offset")?,
    })
}

/// Pass one of accurate two-pass normalization: analyze the trimmed, filtered
/// program loudness without writing a media file. The audio track selection
/// (including a replacement file) and all pre-loudnorm filters must match the
/// encoding pass exactly, or the measurement is meaningless.
pub fn build_loudness_measure_args(
    input: &Path, o: &EncodeOptions,
) -> Result<Vec<OsString>, String> {
    validate_options(o)?;
    if !o.two_pass_audio || !o.normalize_audio {
        return Err("Loudness measurement requires two-pass normalization".into());
    }
    let mut args: Vec<OsString> = ["-nostdin", "-hide_banner", "-loglevel", "info", "-nostats"]
        .iter().map(|v| OsString::from(*v)).collect();
    macro_rules! arg { ($value:expr) => { args.push(OsString::from(($value).to_string())) }; }
    arg!("-i"); args.push(input.as_os_str().to_owned());
    if let Some(replacement) = &o.audio_replacement {
        if !replacement.is_file() {
            return Err(format!("Replacement audio file does not exist: {}", replacement.display()));
        }
        arg!("-i"); args.push(replacement.as_os_str().to_owned());
    }
    if o.start_seconds > 0.0 {
        arg!("-ss"); arg!(&format!("{:.3}", o.start_seconds));
    }
    if o.end_seconds > 0.0 {
        arg!("-t"); arg!(&format!("{:.3}", o.end_seconds - o.start_seconds));
    }
    let audio_input = if o.audio_replacement.is_some() { 1 } else { 0 };
    arg!("-map"); arg!(&format!("{audio_input}:a:{}", o.audio_stream.max(0)));
    let mut without_loudnorm = o.clone();
    without_loudnorm.normalize_audio = false;
    let mut filters = audio_filters(&without_loudnorm, None)?;
    filters.push(format!("loudnorm=I={}:TP=-1.5:LRA=11:print_format=json",
        o.normalization_target_lufs));
    arg!("-af"); arg!(&filters.join(","));
    for a in ["-vn", "-sn", "-dn", "-f", "null"] { arg!(a); }
    arg!("-");
    Ok(args)
}

pub fn build_two_pass_args(
    input: &Path, temp_output: &Path, options: &EncodeOptions,
    pass: u8, passlog: &Path,
) -> Result<Vec<OsString>, String> {
    build_two_pass_args_with_loudness(input, temp_output, options, pass, passlog, None)
}

pub fn build_two_pass_args_with_loudness(
    input: &Path, temp_output: &Path, options: &EncodeOptions,
    pass: u8, passlog: &Path, measurement: Option<&LoudnessMeasure>,
) -> Result<Vec<OsString>, String> {
    if !options.two_pass || !matches!(pass, 1 | 2) {
        return Err("Two-pass arguments require pass 1 or 2 and two-pass mode".into());
    }
    // These passes use a private working directory for x265's stats. Resolve
    // input/output paths first, so a relative user path still reaches its file.
    let absolute_input = fs::canonicalize(input)
        .map_err(|error| format!("Cannot resolve two-pass input: {error}"))?;
    let absolute_output = if temp_output.is_absolute() {
        temp_output.to_owned()
    } else {
        std::env::current_dir().map_err(|error| error.to_string())?.join(temp_output)
    };
    // Video analysis pass should not instantiate an audio mix graph that has
    // no consumer once -an disables output audio. Mix only on pass two.
    let mut first_pass_options = options.clone();
    if pass == 1 {
        first_pass_options.audio_mix_secondary_stream = -1;
        first_pass_options.audio_mix_extra_tracks.clear();
    }
    let mut args = build_args_with_loudness(&absolute_input, &absolute_output,
        if pass == 1 { &first_pass_options } else { options },
        if pass == 1 { None } else { measurement })?;
    args.pop();
    if options.preset == Preset::H265 {
        // Generic FFmpeg -pass can exit successfully while x265 writes EMPTY
        // stats. Use x265-native pass/stat settings in the private cwd.
        let suffix = format!("pass={pass}:stats=encode.stats");
        if let Some(index) = args.iter().position(|item| item == "-x265-params") {
            args[index + 1].push(":");
            args[index + 1].push(&suffix);
        } else {
            args.push(OsString::from("-x265-params"));
            args.push(OsString::from(suffix));
        }
    } else {
        args.extend([OsString::from("-pass"), OsString::from(pass.to_string()),
            OsString::from("-passlogfile"), passlog.as_os_str().to_owned()]);
    }
    if pass == 1 {
        // Pass 1 decodes/filters video with the selected encoder, but MUST NOT
        // waste resources encoding audio or writing a regular media file.
        args.extend(["-an", "-sn", "-dn", "-f", "null", "-"]
            .into_iter().map(OsString::from));
    } else {
        args.push(absolute_output.as_os_str().to_owned());
    }
    Ok(args)
}

/// A dedicated, collision-safe folder for one attachment extraction job.
fn attachment_output_dir(input: &Path, o: &EncodeOptions) -> Result<PathBuf, String> {
    let parent = o.output_dir.as_deref().or_else(|| input.parent())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() { return Err(format!("Output directory does not exist: {}", parent.display())); }
    let stem = input.file_stem().and_then(|v| v.to_str()).unwrap_or("media");
    for index in 0..100_000 {
        let suffix = if index == 0 { String::new() } else { format!("_{index}") };
        let candidate = parent.join(format!("{stem}_attachments{suffix}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
            Err(error) => return Err(format!(
                "Cannot create attachment folder {}: {error}", candidate.display())),
        }
    }
    Err("Too many attachment folder name collisions".into())
}

/// Extract all attachments of one Matroska source into a dedicated folder
/// and leave a manifest next to the dumped files.
/// Image sequence exports write numbered frames straight into the output
/// folder: there is no single file to reserve, temp and rename. The `-n`
/// flag every command carries makes FFmpeg refuse to touch existing frames.
fn run_sequence_job(
    id: u64, input: &Path, options: &EncodeOptions, tx: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
    let output = output_path(input, options)?;
    let args = build_args(input, &output, options)?;
    let _ = tx.send(Event::Started { id, output: output.clone() });
    run_ffmpeg_command(id, &options.ffmpeg, &args, tx, cancelled,
        PassSpec { pass: 1, two_pass: true, report_lines: 64 }, None)?;
    if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
    let _ = tx.send(Event::Completed { id, output });
    Ok(())
}

/// The yt-dlp invocation for a URL: a unique output template keeps
/// concurrent downloads apart, and `--` keeps a URL that starts with a
/// dash from being read as an option.
pub fn download_args(url: &str, directory: &Path, id: u64) -> Result<Vec<OsString>, String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("Download URL must start with http:// or https://".into());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Download URL must not contain spaces or line breaks".into());
    }
    Ok(["--no-playlist", "--restrict-filenames", "-f", "bv*+ba/b",
        "-P", &directory.to_string_lossy(),
        "-o", &format!("dl-{id}.%(ext)s"), "--", trimmed]
        .iter().map(|value| OsString::from(*value)).collect())
}

/// Run yt-dlp in the background and report the finished file through the
/// event channel, so the queue picks it up like a dropped file.
pub fn start_download(
    id: u64, url: &str, tool: &Path, output_dir: &Path, tx: Sender<Event>,
) {
    let url = url.to_owned();
    let tool = tool.to_path_buf();
    let output_dir = output_dir.to_path_buf();
    std::thread::spawn(move || {
        let fail = |message: String| {
            let _ = tx.send(Event::DownloadFailed { id, message });
        };
        let Ok(args) = download_args(&url, &output_dir, id) else {
            return fail("Invalid download URL".into());
        };
        let mut command = Command::new(&tool);
        command.args(&args).stdin(Stdio::null());
        // Keep only the last three stderr lines: yt-dlp logs are verbose
        // and the event message must stay readable.
        if let Err(error) = run_tool_output(&mut command, "yt-dlp", "yt-dlp failed", 3) {
            return fail(error);
        }
        // The unique template makes the produced file easy to find even
        // when the extension is unknown before the download.
        let prefix = format!("dl-{id}.");
        let found = std::fs::read_dir(&output_dir).ok().into_iter().flatten()
            .filter_map(|entry| entry.ok())
            .find(|entry| entry.file_name().to_string_lossy().starts_with(&prefix));
        match found {
            Some(entry) => { let _ = tx.send(Event::Downloaded { id, path: entry.path() }); }
            None => fail("yt-dlp finished without producing a file".into()),
        }
    });
}

fn run_attachment_job(
    id: u64, input: &Path, options: &EncodeOptions, tx: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
    let args = build_attachment_args(input)?;
    let output = attachment_output_dir(input, options)?;
    let _ = tx.send(Event::Started { id, output: output.clone() });
    run_ffmpeg_command(id, &options.ffmpeg, &args, tx,
        cancelled, PassSpec { pass: 1, two_pass: false, report_lines: 64 }, Some(&output))?;
    if cancelled.load(Ordering::SeqCst) {
        let _ = fs::remove_dir_all(&output);
        return Err("Cancelled".into());
    }
    let mut names: Vec<String> = fs::read_dir(&output)
        .map_err(|error| format!("Cannot list extracted attachments: {error}"))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy() != "attachments.txt")
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    fs::write(output.join("attachments.txt"), format!(
        "Rust Encoder attachments: {}\nInput: {}\n\n{}\n",
        names.len(), input.display(), names.join("\n")))
        .map_err(|error| format!("Could not save attachment manifest: {error}"))?;
    let _ = tx.send(Event::Completed { id, output });
    Ok(())
}

/// Which pass of an encode this run represents, and how many of its stderr
/// lines to keep for diagnostics.
struct PassSpec {
    pass: u8,
    two_pass: bool,
    report_lines: usize,
}

/// One FFmpeg pass. Both stdout progress and stderr diagnostics are drained
/// concurrently, so noisy encoder logs cannot deadlock on a full pipe.
fn run_ffmpeg_command(
    id: u64, ffmpeg: &Path, args: &[OsString], tx: &Sender<Event>,
    cancelled: &AtomicBool, spec: PassSpec,
    working_directory: Option<&Path>,
) -> Result<Vec<String>, String> {
    let PassSpec { pass, two_pass, report_lines } = spec;
    let executable = if ffmpeg.is_file() {
        fs::canonicalize(ffmpeg).unwrap_or_else(|_| ffmpeg.to_owned())
    } else { ffmpeg.to_owned() };
    let mut command = Command::new(&executable);
    command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(directory) = working_directory { command.current_dir(directory); }
    // The guard kills and reaps the child on any early exit (including the
    // `?` below), so a failed or cancelled job never leaves a zombie FFmpeg.
    let mut child = ChildGuard::new(command.spawn().map_err(|error|
        format!("Cannot launch {}: {error}", executable.display()))?);
    let (progress_tx, progress_rx) = crossbeam_channel::unbounded::<String>();
    let stdout = child.stdout().ok_or("Cannot capture FFmpeg progress")?;
    let reader_handle = thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) => { if progress_tx.send(line).is_err() { break; } }
                Err(_) => break,
            }
        }
    });
    let stderr = child.stderr().ok_or("Cannot capture FFmpeg diagnostics")?;
    let errors = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(64)));
    let sink = Arc::clone(&errors);
    let stderr_handle = thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            match line {
                Ok(line) => {
                    if let Ok(mut tail) = sink.lock() {
                        if tail.len() == report_lines { tail.pop_front(); }
                        tail.push_back(line.chars().take(4096).collect());
                    }
                }
                Err(_) => break,
            }
        }
    });
    let mut progress = ProgressFields::default();
    let (status, was_cancelled) = loop {
        if cancelled.load(Ordering::SeqCst) {
            if let Err(error) = child.kill() {
                eprintln!("Could not kill cancelled FFmpeg: {error}");
            }
            let status = child.wait().map_err(|e| format!("Cannot reap cancelled FFmpeg: {e}"))?;
            break (status, true);
        }
        if let Ok(line) = progress_rx.recv_timeout(Duration::from_millis(125))
            && parse_progress_line(&line, &mut progress) {
            let speed = if two_pass {
                format!("Pass {pass}/2 · {}", progress.speed)
            } else { progress.speed.clone() };
            let _ = tx.send(Event::Progress {
                id, elapsed_sec: progress.elapsed_sec, speed, pass
            });
        }
        match child.try_wait() {
            Ok(Some(status)) => break (status, false),
            Ok(None) => {},
            Err(error) => {
                // The guard kills and reaps the child when it drops here.
                return Err(format!("Cannot wait for FFmpeg: {error}"));
            }
        }
    };
    let _ = reader_handle.join();
    let _ = stderr_handle.join();
    if was_cancelled || cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
    let diagnostics = errors.lock().ok()
        .map(|lines| lines.iter().cloned().collect::<Vec<_>>())
        .unwrap_or_else(|| vec!["Could not read FFmpeg diagnostics".into()]);
    if !status.success() {
        return Err(format!("FFmpeg pass {pass} exited with {status}: {}",
            if diagnostics.is_empty() {
                "No details; inspect codecs and input".to_owned()
            } else { diagnostics.join("\n") }));
    }
    Ok(diagnostics)
}

fn run_job(
    id: u64, input: &Path, options: &EncodeOptions, tx: &Sender<Event>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
    // Attachment extraction writes loose files into a dedicated folder and
    // has no single-output temporary/finalize flow.
    if options.preset == Preset::ExtractAttachments {
        return run_attachment_job(id, input, options, tx, cancelled);
    }
    if matches!(options.preset, Preset::PngSequence | Preset::JpegSequence
        | Preset::TiffSequence) {
        return run_sequence_job(id, input, options, tx, cancelled);
    }
    let output = output_path(input, options)?;
    let reserved = temporary_output(&output, id)?;
    let temp = &reserved.path;
    // Always validate the command BEFORE broadcasting Started.
    build_args(input, temp, options)?;
    let _ = tx.send(Event::Started { id, output: output.clone() });
    let report_lines = if options.preset.report() { 4096 } else { 64 };
    let execute = (|| -> Result<Vec<String>, String> {
        // Accurate audio normalization measures the real program loudness
        // first, then encodes with the measured values for a linear result.
        let measurement = if options.two_pass_audio && options.normalize_audio {
            let measure_args = build_loudness_measure_args(input, options)?;
            let lines = run_ffmpeg_command(id, &options.ffmpeg, &measure_args, tx,
                cancelled, PassSpec { pass: 1, two_pass: true, report_lines: 4096 }, None)?;
            if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
            Some(parse_loudness_measure(&lines)?)
        } else { None };
        if options.two_pass {
            let stats = PassLogDir::create(temp, id)?;
            let prefix = stats.prefix();
            let first = build_two_pass_args(input, temp, options, 1, &prefix)?;
            let second = build_two_pass_args_with_loudness(
                input, temp, options, 2, &prefix, measurement.as_ref())?;
            run_ffmpeg_command(id, &options.ffmpeg, &first, tx,
                cancelled, PassSpec { pass: 1, two_pass: true, report_lines }, Some(&stats.0))?;
            if cancelled.load(Ordering::SeqCst) { return Err("Cancelled".into()); }
            if options.preset == Preset::H265 {
                let stats_path = stats.0.join("encode.stats");
                let stats_size = fs::metadata(&stats_path)
                    .map_err(|error| format!("x265 did not write pass-one statistics: {error}"))?
                    .len();
                if stats_size == 0 {
                    return Err("x265 pass-one statistics were empty; refusing invalid two-pass output".into());
                }
            }
            run_ffmpeg_command(id, &options.ffmpeg, &second, tx,
                cancelled, PassSpec { pass: 2, two_pass: true, report_lines }, Some(&stats.0))
        } else {
            let final_args = build_args_with_loudness(input, temp, options, measurement.as_ref())?;
            run_ffmpeg_command(id, &options.ffmpeg, &final_args, tx,
                cancelled, PassSpec { pass: 1, two_pass: false, report_lines }, None)
        }
    })();
    let diagnostics = match execute {
        Ok(lines) => lines,
        Err(error) => {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
    };
    if cancelled.load(Ordering::SeqCst) {
        let _ = fs::remove_file(temp);
        return Err("Cancelled".into());
    }
    if options.preset.report() {
        fs::write(temp, format!("Rust Encoder analysis: {:?}\nInput: {}\n\n{}\n",
            options.preset, input.display(), diagnostics.join("\n")))
            .map_err(|error| format!("Could not save media analysis report: {error}"))?;
    }
    let destination = finalize_with_retry(temp, input, options, &output)?;
    let _ = tx.send(Event::Completed { id, output: destination });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options(preset: Preset) -> EncodeOptions {
        EncodeOptions { preset, quality: 23,
            output_bit_depth: 0, color_signal: ColorSignal::Automatic,
            use_video_bitrate: false, two_pass: false, video_bitrate_kbps: 4000,
            max_video_bitrate_kbps: 0, encoder_speed: 1, encoder_threads: 0,
            keyframe_interval: 0, faststart: true,
            target_width: 0, audio_bitrate_kbps: 192, audio_codec: AudioCodec::Auto,
            start_seconds: 0.0, end_seconds: 0.0, normalize_audio: false, normalization_target_lufs: -16,
            audio_fade_in_seconds: 0.0, video_fade_in_seconds: 0.0,
            audio_fade_out_seconds: 0.0, video_fade_out_seconds: 0.0,
            hardware_encoder: HardwareEncoder::Software,
            gpu_decoding: GpuAccel::Auto, gpu_filtering: GpuAccel::Auto,
            frame_rate: 0, frame_rate_numerator: 0, frame_rate_denominator: 1, crop_width: 0, crop_height: 0, crop_x: 0, crop_y: 0,
            rotate_degrees: 0, flip_horizontal: false, flip_vertical: false,
            audio_stream: -1, audio_mix_secondary_stream: -1, audio_mix_extra_tracks: Vec::new(), subtitle_stream: -1, video_stream: 0,
            deinterlace: false, broadcast_video_limiter: false,
            video_detail_amount: 0, video_grain_amount: 0,
            video_nlmeans_strength: 0, video_deflicker_amount: 0,
            denoise: false, sharpen: false,
            brightness: 0.0, contrast: 1.0, saturation: 1.0, gamma: 1.0,
            audio_channels: 0, audio_sample_rate: 0, audio_gain_db: 0.0, audio_offset_seconds: 0.0, audio_highpass_hz: 0, audio_lowpass_hz: 0, audio_equalizer_db: 0.0, audio_equalizer_hz: 1000, audio_eq_bands_db: [0.0; 5],
            two_pass_audio: false, audio_replacement: None,
            audio_swap_stereo: false, audio_channel_gains: [1.0; 8],
            audio_channel_extract: u8::MAX, source_audio_channels: 0,
            subtitle_burn_in: false, subtitle_burn_font_size: 0, subtitle_burn_margin: 0,
            subtitle_burn_position_top: false, external_subtitle: None,
            subtitle_language: String::new(), subtitle_title: String::new(),
            attachment_paths: Vec::new(),
            lut: None, hdr_to_sdr: false, convert_color_space: 0,
            hdr_mastering: false, hdr_mastering_peak: 1000, hdr_max_cll: 0, hdr_max_fall: 0,
            source_color_primaries: String::new(), source_color_transfer: String::new(),
            source_color_matrix: String::new(),
            cut_ranges: Vec::new(),
            audio_track_language: String::new(), audio_track_title: String::new(),
            video_track_title: String::new(),
            frame_interpolation: false, fps_mode: 0, watermark: None,
            watermark_position: 8, watermark_scale_percent: 20, watermark_opacity: 100,
            source_video_width: 0,
            detection_threshold_db: 0.0, detection_min_duration: 0.0,
            black_pixel_threshold: 0,
            image_sequence_import: false, sequence_framerate: 0, strip_metadata: false,
            output_dir: None, ffmpeg: PathBuf::from("ffmpeg") }
    }
    #[test]
    fn parse_progress() {
        let mut p = ProgressFields::default();
        assert!(!parse_progress_line("out_time_us=2500000", &mut p));
        assert!(!parse_progress_line("speed=3.2x", &mut p));
        assert!(parse_progress_line("progress=continue", &mut p));
        assert_eq!(p.elapsed_sec, 2.5);
        assert_eq!(p.speed, "3.2x");
        assert_eq!(parse_timestamp("00:01:30.250"), Some(90.25));
    }
    #[test]
    fn invalid_trim_rejected() {
        let mut o = options(Preset::H264);
        o.start_seconds = 20.0;
        o.end_seconds = 12.0;
        assert!(validate_options(&o).is_err());
    }
    #[test]
    fn submillisecond_trim_is_rejected_before_ffmpeg() {
        let mut o = options(Preset::H264);
        o.start_seconds = 5.0;
        o.end_seconds = 5.0001;
        assert!(validate_options(&o).is_err());
        o.end_seconds = 5.001;
        assert!(validate_options(&o).is_ok());
    }
    #[test]
    fn output_names_do_not_overwrite_input() {
        let tmp = crate::media::test_temp_dir();
        let mut o = options(Preset::H264);
        o.output_dir = Some(tmp.clone());
        let path = output_path(&tmp.join("sample.mp4"), &o).unwrap();
        assert_ne!(path, tmp.join("sample.mp4"));
        assert_eq!(path.extension().and_then(|x| x.to_str()), Some("mp4"));
    }
    #[test]
    fn rewrap_and_legacy_mkv_rewrap_never_share_an_output_name() {
        // Preset::Rewrap (the generalized Shutter function) and the legacy
        // Preset::RemuxMkv both write Matroska; their output tags must stay
        // distinct so two jobs on one input cannot overwrite each other.
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-rewrap-tags-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"input").unwrap();
        let mut rewrap = options(Preset::Rewrap);
        rewrap.output_dir = Some(dir.clone());
        let mut remux = options(Preset::RemuxMkv);
        remux.output_dir = Some(dir.clone());
        let rewrap_path = output_path(&input, &rewrap).unwrap();
        let remux_path = output_path(&input, &remux).unwrap();
        assert_ne!(rewrap_path, remux_path);
        assert!(rewrap_path.to_string_lossy().ends_with("_rewrap.mkv"));
        assert!(remux_path.to_string_lossy().ends_with("_rewrap_mkv.mkv"));
        let _ = fs::remove_file(&input);
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn dropping_reservation_cleans_partial_without_touching_final_output() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-temp-drop-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join("movie.mp4");
        fs::write(&output, b"finished output").unwrap();
        let reservation = temporary_output(&output, 301).unwrap();
        let path = reservation.path.clone();
        let lock = reservation.lock.clone();
        fs::write(&path, b"incomplete encoding").unwrap();
        drop(reservation);
        assert!(!path.exists());
        assert!(!lock.exists());
        assert_eq!(fs::read(output).unwrap(), b"finished output");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn temporary_output_reservations_are_exclusive() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-reservation-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join("movie.mp4");
        let first = temporary_output(&output, 77).unwrap();
        let second = temporary_output(&output, 77).unwrap();
        assert_ne!(first.path, second.path);
        assert!(first.lock.exists());
        let lock = first.lock.clone();
        drop(first);
        assert!(!lock.exists());
        drop(second);
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn dangling_symlink_temporary_name_is_not_reused() {
        use std::os::unix::fs::symlink;
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-temp-link-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let output = dir.join("movie.mp4");
        let occupied = dir.join(format!(
            ".movie.rust-encoder-{}-818-0.partial.mp4", std::process::id()));
        symlink(dir.join("missing-target"), &occupied).unwrap();
        let temp = temporary_output(&output, 818).unwrap();
        assert_eq!(temp.path, dir.join(format!(
            ".movie.rust-encoder-{}-818-1.partial.mp4", std::process::id())));
        assert!(fs::symlink_metadata(&occupied).unwrap().file_type().is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn dangling_symlink_output_name_is_not_reused() {
        use std::os::unix::fs::symlink;
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-dangling-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"input").unwrap();
        let mut o = options(Preset::H264);
        o.output_dir = Some(dir.clone());
        let first = dir.join("source_h264.mp4");
        symlink(dir.join("missing-target"), &first).unwrap();
        let output = output_path(&input, &o).unwrap();
        assert_eq!(output, dir.join("source_h264_1.mp4"));
        assert!(fs::symlink_metadata(&first).unwrap().file_type().is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn output_collision_at_finalization_preserves_both_files() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-collision-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"source").unwrap();
        let mut o = options(Preset::H264);
        o.output_dir = Some(dir.clone());
        let initially_free = output_path(&input, &o).unwrap();
        // Simulate a second job claiming the name during encoding.
        fs::write(&initially_free, b"other job").unwrap();
        let temp = temporary_output(&initially_free, 900).unwrap();
        fs::write(&temp.path, b"encoded payload").unwrap();
        let new_destination = finalize_with_retry(&temp.path, &input, &o, &initially_free).unwrap();
        assert_ne!(new_destination, initially_free);
        assert_eq!(fs::read(&initially_free).unwrap(), b"other job");
        assert_eq!(fs::read(&new_destination).unwrap(), b"encoded payload");
        assert!(!temp.path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn hard_linked_output_cannot_alias_input() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-hardlink-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        let alias = dir.join("alias.mkv");
        fs::write(&input, b"original bytes").unwrap();
        fs::hard_link(&input, &alias).unwrap();
        let error = build_args(&input, &alias, &options(Preset::RemuxMkv)).unwrap_err();
        assert!(error.contains("hard-linked"), "{error}");
        assert_eq!(fs::read(&input).unwrap(), b"original bytes");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn existing_output_alias_cannot_replace_input() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-alias-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mp4");
        fs::write(&input, b"original").unwrap();
        let alias = dir.join(".").join("source.mp4");
        assert!(build_args(&input, &alias, &options(Preset::H264)).is_err());
        assert_eq!(fs::read(&input).unwrap(), b"original");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn existing_unrelated_temporary_output_is_rejected() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-existing-temp-{}-{:?}",
            std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        let temp = dir.join("claimed.mp4");
        fs::write(&input, b"source").unwrap();
        fs::write(&temp, b"other job's output").unwrap();
        assert!(build_args(&input, &temp, &options(Preset::H264)).is_err());
        assert_eq!(fs::read(&temp).unwrap(), b"other job's output");
        fs::remove_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn dangling_symlink_temporary_output_is_rejected() {
        use std::os::unix::fs::symlink;
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-existing-link-{}-{:?}",
            std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        let temp = dir.join("dangling.mp4");
        fs::write(&input, b"source").unwrap();
        symlink(dir.join("nonexistent"), &temp).unwrap();
        assert!(build_args(&input, &temp, &options(Preset::H264)).is_err());
        assert!(fs::symlink_metadata(&temp).unwrap().file_type().is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn args_do_not_require_shell_interpolation() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = crate::media::test_temp_dir().join(format!("encoder-test-{}-{}.mp4", std::process::id(), "special &;$'"));
        std::fs::write(&tmp, b"not video").unwrap();
        let out = tmp.with_extension("mkv");
        let a = build_args(&tmp, &out, &options(Preset::RemuxMkv)).unwrap();
        assert!(a.iter().any(|v| v.as_os_str() == tmp.as_os_str()));
        assert!(!a.iter().any(|v| v.to_string_lossy() == "sh"));
        std::fs::remove_file(tmp)?;
        Ok(())
    }
    #[test]
    fn all_presets_create_non_shell_commands() -> Result<(), Box<dyn std::error::Error>> {
        let input = crate::media::test_temp_dir().join(format!("rust-encoder-fixture-{}.mkv", std::process::id()));
        std::fs::write(&input, b"test").unwrap();
        for preset in Preset::ALL {
            if preset == Preset::ExtractAttachments {
                // The attachment extractor has its own folder command.
                let args = build_attachment_args(&input).unwrap();
                assert!(args.windows(2).any(|p| p[0] == "-i" && p[1] == input));
                continue;
            }
            let mut o = options(preset);
            if preset == Preset::SplitAudio {
                // Split audio requires the per-channel expansion context.
                o.audio_channel_extract = 0;
                o.source_audio_channels = 2;
            }
            if preset == Preset::Dnxhd {
                // DNxHD demands an explicit target bitrate (validation rule).
                o.use_video_bitrate = true;
            }
            if preset == Preset::ReplaceAudio {
                // The replace-audio function swaps in an external file.
                let replacement = input.with_file_name("rust-encoder-replacement.wav");
                std::fs::write(&replacement, b"audio").unwrap();
                o.audio_replacement = Some(replacement.clone());
            }
            if matches!(preset, Preset::PngSequence | Preset::JpegSequence
                | Preset::TiffSequence) {
                // Sequence exports are frame dumps without audio.
                o.audio_stream = -2;
            }
            let args = build_args(&input, &crate::media::test_temp_dir().join(format!("rust-encoder-test-output-{preset:?}.{}", preset.extension())), &o).unwrap();
            assert!(args.iter().any(|a| a.as_os_str() == input.as_os_str()), "{preset:?}");
            assert!(!args.is_empty(), "{preset:?}");
        }
        let _ = std::fs::remove_file(input.with_file_name("rust-encoder-replacement.wav"));
        std::fs::remove_file(input)?;
        Ok(())
    }
    #[test]
    fn filter_chain_tracks_selected_streams() -> Result<(), Box<dyn std::error::Error>> {
        let input = crate::media::test_temp_dir().join(format!("rust-encoder-filter-{}.mkv", std::process::id()));
        std::fs::write(&input, b"test").unwrap();
        let mut o = options(Preset::H264);
        o.crop_width = 640; o.crop_height = 360; o.rotate_degrees = 90;
        o.frame_rate = 30; o.audio_stream = -2; o.subtitle_stream = 0;
        o.video_stream = 1;
        let args = build_args(&input, &input.with_extension("mp4"), &o).unwrap();
        let text = args.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(text.contains(&"0:v:1".to_owned()));
        assert!(text.contains(&"0:s:0".to_owned()));
        assert!(text.iter().any(|x| x.contains("crop=640:360:0:0,transpose=clock,fps=30")));
        assert!(!text.iter().any(|x| x == "-c:a"));
        std::fs::remove_file(input)?;
        Ok(())
    }
    #[test]
    fn advanced_filters_generate_single_video_and_audio_chains() -> Result<(), Box<dyn std::error::Error>> {
        let path = crate::media::test_temp_dir().join(format!("rust-encoder-adv-{}.mkv", std::process::id()));
        std::fs::write(&path, b"test").unwrap();
        let mut o = options(Preset::H264);
        o.deinterlace = true; o.denoise = true; o.sharpen = true;
        o.brightness = 0.1; o.contrast = 1.2; o.saturation = 1.3; o.gamma = 0.9;
        o.audio_channels = 2; o.audio_sample_rate = 48_000; o.audio_gain_db = -3.0;
        o.normalize_audio = true;
        let a: Vec<String> = build_args(&path, &path.with_extension("mp4"), &o).unwrap()
            .iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(a.iter().filter(|a| *a == "-vf").count(), 1);
        assert_eq!(a.iter().filter(|a| *a == "-af").count(), 1);
        assert!(a.iter().any(|a| a.contains("yadif=") && a.contains("hqdn3d=")
            && a.contains("eq=") && a.contains("unsharp=")));
        assert!(a.iter().any(|a| a == "volume=-3.00dB,loudnorm=I=-16:TP=-1.5:LRA=11"));
        assert!(a.windows(2).any(|a| a[0] == "-ac" && a[1] == "2"));
        assert!(a.windows(2).any(|a| a[0] == "-ar" && a[1] == "48000"));
        std::fs::remove_file(path)?;
        Ok(())
    }
    #[test]
    fn incompatible_processing_fails_closed() {
        let mut o = options(Preset::RemuxMkv);
        o.audio_gain_db = 1.0;
        assert!(validate_options(&o).is_err());
        let mut o = options(Preset::H264);
        o.gamma = f32::NAN;
        assert!(validate_options(&o).is_err());
        o.gamma = 1.0; o.audio_stream = -2; o.audio_channels = 1;
        assert!(validate_options(&o).is_err());
        let mut o = options(Preset::RemuxMp4);
        o.deinterlace = true;
        assert!(validate_options(&o).is_err());
    }
    #[test]
    fn normalization_cannot_be_silently_dropped_or_run_without_audio() {
        for preset in [Preset::RemuxMkv, Preset::RemuxMp4,
            Preset::VideoOnly, Preset::FrameMd5, Preset::LoudnessReport] {
            let mut o = options(preset);
            o.normalize_audio = true;
            assert!(validate_options(&o).is_err(), "{preset:?} should reject normalization");
        }
        for preset in [Preset::H264, Preset::H265, Preset::Wav, Preset::Flac] {
            let mut o = options(preset);
            o.normalize_audio = true;
            assert!(validate_options(&o).is_ok(), "{preset:?} should allow normalization");
            o.audio_stream = -2;
            assert!(validate_options(&o).is_err(), "{preset:?} cannot normalize disabled audio");
        }
    }
    #[test]
    fn bitrate_speed_and_gop_controls_generate_valid_ffmpeg_options() -> Result<(), Box<dyn std::error::Error>> {
        let input = crate::media::test_temp_dir().join(format!("encoder-bitrate-{}.mkv", std::process::id()));
        std::fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.use_video_bitrate = true; o.video_bitrate_kbps = 2400;
        o.max_video_bitrate_kbps = 4000; o.encoder_speed = 0;
        o.encoder_threads = 4; o.keyframe_interval = 60; o.faststart = false;
        let args: Vec<String> = build_args(&input, &input.with_extension("mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        for (key, val) in [("-b:v", "2400k"), ("-maxrate", "4000k"),
            ("-bufsize", "8000k"), ("-preset", "fast"),
            ("-threads:v", "4"), ("-g", "60")] {
            assert!(args.windows(2).any(|a| a[0] == key && a[1] == val), "{key}");
        }
        assert!(!args.iter().any(|v| v == "-crf" || v == "-movflags"));
        o.max_video_bitrate_kbps = 100;
        assert!(validate_options(&o).is_err());
        o.max_video_bitrate_kbps = 0; o.video_bitrate_kbps = 0;
        assert!(validate_options(&o).is_err());
        std::fs::remove_file(input)?;
        Ok(())
    }

    #[test]
    fn two_pass_commands_are_safe_and_isolated() -> Result<(), Box<dyn std::error::Error>> {
        let input = crate::media::test_temp_dir().join(format!("two-pass-{}.mkv", std::process::id()));
        std::fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.use_video_bitrate = true;
        o.two_pass = true;
        let out = input.with_extension("mp4");
        let dir = PassLogDir::create(&out, 42).unwrap();
        let first = build_two_pass_args(&input, &out, &o, 1, &dir.prefix()).unwrap();
        let second = build_two_pass_args(&input, &out, &o, 2, &dir.prefix()).unwrap();
        assert_eq!(first.last().unwrap(), "-");
        assert_eq!(second.last().unwrap(), out.as_os_str());
        assert!(first.windows(2).any(|v| v[0] == "-pass" && v[1] == "1"));
        assert!(second.windows(2).any(|v| v[0] == "-pass" && v[1] == "2"));
        assert!(first.iter().any(|x| x == "-an"));
        assert!(first.iter().any(|x| x == "-f"));
        assert!(!second.iter().any(|x| x == "-f"));
        o.use_video_bitrate = false;
        assert!(validate_options(&o).is_err());
        o.use_video_bitrate = true;
        o.hardware_encoder = HardwareEncoder::Nvenc;
        assert!(validate_options(&o).is_err());
        o.hardware_encoder = HardwareEncoder::Software;
        o.preset = Preset::H265;
        assert!(validate_options(&o).is_ok());
        let hevc_first = build_two_pass_args(&input, &out, &o, 1, &dir.prefix()).unwrap();
        assert!(hevc_first.windows(2).any(|v| v[0] == "-x265-params"
            && v[1].to_string_lossy().contains("pass=1:stats=encode.stats")));
        assert!(!hevc_first.iter().any(|value| value == "-passlogfile"));
        let path = dir.0.clone();
        drop(dir);
        assert!(!path.exists());
        std::fs::remove_file(input)?;
        Ok(())
    }

    #[test]
    fn ten_bit_and_hdr_tags_are_explicit_and_codec_scoped() -> Result<(), Box<dyn std::error::Error>> {
        let input = crate::media::test_temp_dir().join(format!("encoder-color-{}.mkv", std::process::id()));
        std::fs::write(&input, b"test").unwrap();
        let mut settings = options(Preset::Av1);
        settings.output_bit_depth = 10;
        settings.color_signal = ColorSignal::Bt2020Pq;
        let result: Vec<_> = build_args(&input, &input.with_extension("av1.mkv"), &settings)
            .unwrap().into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(result.windows(2).any(|p| p[0] == "-pix_fmt" && p[1] == "yuv420p10le"));
        assert!(result.windows(2).any(|p| p[0] == "-svtav1-params"
            && p[1] == "color-primaries=9:transfer-characteristics=16:matrix-coefficients=9"));
        settings.output_bit_depth = 8;
        assert!(validate_options(&settings).is_err());
        settings.output_bit_depth = 10;
        settings.preset = Preset::H264;
        assert!(validate_options(&settings).is_err());
        settings.preset = Preset::H265;
        let result = build_args(&input, &input.with_extension("mp4"), &settings).unwrap();
        assert!(result.windows(2).any(|p| p[0] == "-x265-params"
            && p[1] == "colorprim=9:transfer=16:colormatrix=9"));
        settings.hardware_encoder = HardwareEncoder::Nvenc;
        assert!(validate_options(&settings).is_err());
        std::fs::remove_file(input)?;
        Ok(())
    }

    #[test]
    fn peak_bitrate_requires_target_bitrate() {
        let mut o = options(Preset::H264);
        o.max_video_bitrate_kbps = 8000;
        assert!(validate_options(&o).is_err());
        o.use_video_bitrate = true;
        assert!(validate_options(&o).is_ok());
    }
    #[test]
    fn amf_speed_selector_maps_to_native_quality_presets() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-amf-speed-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        for preset in [Preset::H264, Preset::H265] {
            for (speed, expected) in [(0, "speed"), (1, "balanced"), (2, "quality")] {
                let mut o = options(preset);
                o.hardware_encoder = HardwareEncoder::Amf;
                o.encoder_speed = speed;
                let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
                assert!(args.windows(2).any(|pair| pair[0] == "-quality" && pair[1] == expected));
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nvenc_speed_selector_maps_to_native_presets() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-nvenc-speed-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        for (speed, expected) in [(0, "p1"), (1, "p4"), (2, "p7")] {
            let mut o = options(Preset::H264);
            o.hardware_encoder = HardwareEncoder::Nvenc;
            o.encoder_speed = speed;
            let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
            assert!(args.windows(2).any(|pair| pair[0] == "-preset" && pair[1] == expected));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nvenc_target_bitrate_explicitly_uses_vbr() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-nvenc-vbr-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.hardware_encoder = HardwareEncoder::Nvenc;
        o.use_video_bitrate = true;
        o.video_bitrate_kbps = 4500;
        let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-rc" && p[1] == "vbr"));
        assert!(args.windows(2).any(|p| p[0] == "-b:v" && p[1] == "4500k"));
        assert!(!args.iter().any(|p| p == "-cq"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn four_shutter_video_effects_translate_to_verified_ffmpeg_filters() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-shutter-effects-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H265);
        o.video_detail_amount = 6;
        o.video_grain_amount = 50;
        o.video_nlmeans_strength = 8;
        o.video_deflicker_amount = 40;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let value = p[1].to_string_lossy();
            value.contains("smartblur=1.0:-0.6")
                && value.contains("noise=c0s=10:c1s=0:c2s=0:c3s=0:c0f=t+u")
                && value.contains("nlmeans=s=8:p=3:r=6:pc=0")
                && value.contains("deflicker=s=53")
        }));
        o.video_nlmeans_strength = 11;
        assert!(validate_options(&o).is_err());
        o.video_nlmeans_strength = 8;
        o.video_detail_amount = -11;
        assert!(validate_options(&o).is_err());
        o.video_detail_amount = 6;
        o.preset = Preset::Wav;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn limiter_converts_filter_depth_before_clipping() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-limiter-depth-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H265);
        o.broadcast_video_limiter = true;
        o.output_bit_depth = 10;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("format=yuv420p10le,limiter=min=64:max=940")));
        o.output_bit_depth = 8;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("format=yuv420p,limiter=min=16:max=235")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn video_limiter_emits_legal_levels_for_output_depth() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-limiter-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut options = options(Preset::H265);
        options.broadcast_video_limiter = true;
        let args = build_args(&input, &dir.join("out.mp4"), &options).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("limiter=min=16:max=235")));
        options.output_bit_depth = 10;
        let args = build_args(&input, &dir.join("out.mp4"), &options).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("limiter=min=64:max=940")));
        options.preset = Preset::Wav;
        assert!(validate_options(&options).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn graphic_equalizer_combines_bands_and_rejects_invalid_gain() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-graphic-eq-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.wav");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::Wav);
        o.audio_eq_bands_db = [3.0, 0.0, -2.0, 0.0, 1.5];
        let args = build_args(&input, &dir.join("out.wav"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].to_string_lossy().contains(
                "equalizer=f=100:t=q:w=1:g=3.00,equalizer=f=1000:t=q:w=1:g=-2.00,equalizer=f=10000:t=q:w=1:g=1.50")));
        o.audio_eq_bands_db[0] = f32::NAN;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn parametrized_equalizer_emits_filter_and_rejects_invalid_settings() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-param-eq-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.wav");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::Wav);
        o.audio_equalizer_hz = 2500;
        o.audio_equalizer_db = -3.5;
        let args = build_args(&input, &dir.join("out.wav"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].to_string_lossy().contains("equalizer=f=2500:t=q:w=1:g=-3.50")));
        o.audio_equalizer_hz = 0;
        assert!(validate_options(&o).is_err());
        o.audio_equalizer_hz = 2500;
        o.audio_equalizer_db = f32::NAN;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn highpass_lowpass_filters_are_validated_and_encoded() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-eq-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.wav");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::Wav);
        o.audio_highpass_hz = 80;
        o.audio_lowpass_hz = 12_000;
        let args = build_args(&input, &dir.join("out.wav"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].to_string_lossy().contains("highpass=f=80,lowpass=f=12000")));
        o.audio_highpass_hz = 16_000;
        assert!(validate_options(&o).is_err());
        o.audio_highpass_hz = 19;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn mix_multiple_tracks_builds_shared_graph_and_rejects_duplicates() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-eight-track-mix-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut opts = options(Preset::Wav);
        opts.audio_stream = 0;
        opts.audio_mix_secondary_stream = 1;
        opts.audio_mix_extra_tracks = vec![2, 3];
        let args = build_args(&input, &dir.join("four.wav"), &opts).unwrap();
        assert!(args.windows(2).any(|w| w[0] == "-filter_complex" && {
            let g = w[1].to_string_lossy();
            g.contains("[0:a:0][0:a:1][0:a:2][0:a:3]amix=inputs=4") && g.ends_with("[mixed_audio]")
        }));
        opts.audio_mix_extra_tracks = vec![2, 2];
        assert!(validate_options(&opts).is_err());
        opts.audio_mix_extra_tracks = vec![0];
        assert!(validate_options(&opts).is_err());
        opts.audio_mix_extra_tracks = vec![32];
        assert!(validate_options(&opts).is_err());
        opts.audio_mix_extra_tracks = vec![2, 3, 4, 5, 6, 7, 8];
        assert!(validate_options(&opts).is_err());
        opts.audio_mix_secondary_stream = -1;
        opts.audio_mix_extra_tracks = vec![2];
        assert!(validate_options(&opts).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn selected_audio_tracks_mix_once_and_keep_effects_on_the_mixed_output() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-mix-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.audio_stream = 0;
        o.audio_mix_secondary_stream = 1;
        o.audio_gain_db = -3.0;
        o.audio_highpass_hz = 80;
        let args = build_args(&input, &dir.join("mixed.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|w| w[0] == "-filter_complex" && {
            let graph = w[1].to_string_lossy();
            graph.starts_with("[0:a:0][0:a:1]amix=inputs=2:duration=longest:dropout_transition=0:normalize=1")
                && graph.contains("highpass=f=80")
                && graph.ends_with("[mixed_audio]")
        }));
        assert!(args.windows(2).any(|w| w[0] == "-map" && w[1] == "[mixed_audio]"));
        assert!(!args.iter().any(|v| v == "-af"));

        o.preset = Preset::Wav;
        let audio_args = build_args(&input, &dir.join("mixed.wav"), &o).unwrap();
        assert!(audio_args.windows(2).any(|w| w[0] == "-map" && w[1] == "[mixed_audio]"));
        assert!(!audio_args.iter().any(|v| v == "-af"));

        o.audio_mix_secondary_stream = 0;
        assert!(validate_options(&o).is_err());
        o.audio_mix_secondary_stream = 1;
        o.audio_stream = -1;
        assert!(validate_options(&o).is_err());
        o.audio_stream = 0;
        o.audio_mix_secondary_stream = 32;
        assert!(validate_options(&o).is_err());
        o.audio_mix_secondary_stream = 1;
        o.preset = Preset::RemuxMkv;
        assert!(validate_options(&o).is_err());
        o.preset = Preset::H264;
        o.use_video_bitrate = true;
        o.two_pass = true;
        assert!(validate_options(&o).is_ok());
        let prefix = dir.join("passlog");
        let first = build_two_pass_args(&input, &dir.join("mixed.mp4"), &o, 1, &prefix).unwrap();
        let second = build_two_pass_args(&input, &dir.join("mixed.mp4"), &o, 2, &prefix).unwrap();
        assert!(first.iter().any(|v| v == "-an"));
        assert!(!first.iter().any(|v| v == "-filter_complex"));
        assert!(second.windows(2).any(|w| w[0] == "-map" && w[1] == "[mixed_audio]"));
        assert!(second.iter().any(|v| v == "-filter_complex"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audio_offsets_generate_delay_or_trim_filters() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-offset-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.audio_offset_seconds = 0.5;
        o.audio_fade_in_seconds = 1.0;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af" && {
            let filter = p[1].to_string_lossy();
            filter.contains("adelay=500:all=1")
                && filter.contains("afade=t=in:st=0.500:d=1.000")
        }));
        o.audio_offset_seconds = -0.5;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af" && {
            let filter = p[1].to_string_lossy();
            filter.contains("atrim=start=0.500,asetpts=PTS-STARTPTS")
                && filter.contains("afade=t=in:st=0.000:d=1.000")
        }));
        o.audio_offset_seconds = f32::INFINITY;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn loudness_target_reaches_ffmpeg_without_silent_substitution() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-lufs-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.normalize_audio = true;
        o.normalization_target_lufs = -23;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].to_string_lossy().contains("loudnorm=I=-23:TP=-1.5:LRA=11")));
        o.normalization_target_lufs = 0;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn fractional_fps_uses_exact_rational_ffmpeg_filter() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-rational-fps-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.frame_rate_numerator = 30_000;
        o.frame_rate_denominator = 1001;
        let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("fps=30000/1001")));
        o.frame_rate_denominator = 0;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn fade_filters_generate_exact_ffmpeg_arguments() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-fades-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.audio_fade_in_seconds = 1.25;
        o.video_fade_in_seconds = 2.5;
        let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|pair| pair[0] == "-af"
            && pair[1].to_string_lossy().contains("afade=t=in:st=0.000:d=1.250")));
        assert!(args.windows(2).any(|pair| pair[0] == "-vf"
            && pair[1].to_string_lossy().contains("fade=t=in:st=0:d=2.500")));
        o.audio_fade_in_seconds = f32::NAN;
        assert!(validate_options(&o).is_err());
        o.audio_fade_in_seconds = 0.0;
        o.video_fade_in_seconds = 601.0;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fade_outs_are_relative_to_selected_trim_duration() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-fade-out-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.audio_fade_out_seconds = 1.5;
        o.video_fade_out_seconds = 2.0;
        assert!(validate_options(&o).is_err());
        o.start_seconds = 2.0;
        o.end_seconds = 12.0;
        let args = build_args(&input, &dir.join("out.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].to_string_lossy().contains("afade=t=out:st=8.500:d=1.500")));
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].to_string_lossy().contains("fade=t=out:st=8.000:d=2.000")));
        o.video_fade_out_seconds = 11.0;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hardware_quality_modes_emit_backend_specific_arguments() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-hw-quality-{}-{:?}", std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.mkv");
        fs::write(&input, b"fixture").unwrap();
        for (backend, expected) in [
            (HardwareEncoder::Nvenc, "-cq"),
            (HardwareEncoder::Qsv, "-global_quality"),
            (HardwareEncoder::Amf, "-qp_i"),
        ] {
            let mut o = options(Preset::H264);
            o.hardware_encoder = backend;
            let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
            assert!(args.iter().any(|arg| arg == expected), "{backend:?}: missing {expected}");
            assert!(!args.iter().any(|arg| arg == "-crf"), "{backend:?} should not use software CRF");
        }
        let mut o = options(Preset::H264);
        o.hardware_encoder = HardwareEncoder::VideoToolbox;
        assert!(build_args(&input, &dir.join("output.mp4"), &o).is_err());
        o.use_video_bitrate = true;
        o.video_bitrate_kbps = 3500;
        let args = build_args(&input, &dir.join("output.mp4"), &o).unwrap();
        assert!(args.windows(2).any(|pair| pair[0] == "-b:v" && pair[1] == "3500k"));
        assert!(!args.iter().any(|arg| arg == "-cq" || arg == "-crf"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unsupported_rate_control_is_not_silently_ignored() {
        for preset in [Preset::ProRes, Preset::Dnxhr] {
            let mut o = options(preset);
            o.use_video_bitrate = true;
            assert!(validate_options(&o).is_err());
            o.use_video_bitrate = false;
            o.max_video_bitrate_kbps = 9000;
            assert!(validate_options(&o).is_err());
        }
        for preset in [Preset::H264, Preset::H265] {
            let mut o = options(preset);
            o.hardware_encoder = HardwareEncoder::VideoToolbox;
            assert!(validate_options(&o).is_err());
            o.use_video_bitrate = true;
            assert!(validate_options(&o).is_ok());
        }
    }
    #[test]
    fn vp9_profile_two_is_used_for_ten_bit_encoding() {
        let dir = crate::media::test_temp_dir().join(format!(
            "rust-encoder-vp9-10bit-{}-{:?}",
            std::process::id(), std::thread::current().id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("video.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut settings = options(Preset::Vp9);
        settings.output_bit_depth = 10;
        let args = build_args(&input, &dir.join("out.webm"), &settings).unwrap();
        assert!(args.windows(2).any(|pair| pair[0] == "-profile:v" && pair[1] == "2"));
        assert!(args.windows(2).any(|pair| pair[0] == "-pix_fmt" && pair[1] == "yuv420p10le"));
        settings.output_bit_depth = 8;
        let args = build_args(&input, &dir.join("out.webm"), &settings).unwrap();
        assert!(!args.iter().any(|argument| argument == "-profile:v"));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn invalid_hardware_codec_rejected() {
        let mut o = options(Preset::ProRes);
        o.hardware_encoder = HardwareEncoder::Nvenc;
        assert!(validate_options(&o).is_err());
    }

    #[test]
    fn hdr_to_sdr_builds_tonemap_chain_with_input_overrides() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-hdr-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("hdr source.mkv");
        fs::write(&input, b"fixture").unwrap();
        // A fully tagged PQ source: no input overrides, chain + SDR tags.
        let mut o = options(Preset::H264);
        o.hdr_to_sdr = true;
        o.source_color_primaries = "bt2020".into();
        o.source_color_transfer = "smpte2084".into();
        o.source_color_matrix = "bt2020nc".into();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let f = &p[1];
            f.contains("zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p")
        }), "{args:?}");
        // SDR bt709 output tags are emitted automatically.
        assert!(args.windows(2).any(|p| p[0] == "-color_primaries" && p[1] == "bt709"));
        assert!(args.windows(2).any(|p| p[0] == "-color_trc" && p[1] == "bt709"));
        // A tagged source runs the plain chain without frame re-tagging.
        assert!(args.windows(2).any(|p| p[0] == "-vf" && !p[1].contains("setparams")));
        // An untagged source prefixes setparams so zscale has a complete path.
        let mut untagged = o.clone();
        untagged.source_color_primaries = String::new();
        untagged.source_color_transfer = String::new();
        untagged.source_color_matrix = String::new();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &untagged).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let f = &p[1];
            f.starts_with("setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc,zscale=t=linear:npl=100,")
        }), "{args:?}");
        // An HLG source keeps its transfer through the re-tagging.
        let mut hlg = untagged.clone();
        hlg.source_color_transfer = "arib-std-b67".into();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &hlg).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].starts_with("setparams=color_primaries=bt2020:color_trc=arib-std-b67:")));
        // Tone mapping a known SDR source is rejected.
        let mut sdr = o.clone();
        sdr.source_color_transfer = "bt709".into();
        assert!(validate_options(&sdr).is_err());
        // Conflicts and gating.
        let mut both = o.clone();
        both.convert_color_space = 1;
        assert!(validate_options(&both).is_err());
        let mut tagged_hdr = o.clone();
        tagged_hdr.color_signal = ColorSignal::Bt2020Pq;
        assert!(validate_options(&tagged_hdr).is_err());
        let mut audio = o.clone();
        audio.preset = Preset::Wav;
        assert!(validate_options(&audio).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn color_space_conversion_and_lut_build_exact_filters() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-conv-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        let lut = dir.join("grade.cube");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&lut, b"LUT_3D_SIZE 2\n0 0 0\n1 1 1\n0 0 0\n1 1 1\n0 0 0\n1 1 1\n0 0 0\n1 1 1\n").unwrap();
        let mut o = options(Preset::H264);
        o.convert_color_space = 1;
        o.source_color_primaries = "bt709".into();
        o.source_color_transfer = "bt709".into();
        o.source_color_matrix = "bt709".into();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].starts_with("zscale=p=bt709:t=bt709:m=bt709:r=tv,format=yuv420p")));
        assert!(args.windows(2).any(|p| p[0] == "-colorspace" && p[1] == "bt709"));
        // BT.2020 conversion re-tags with bt2020 primaries and matrix.
        o.convert_color_space = 2;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].starts_with("zscale=p=bt2020:t=bt709:m=bt2020nc:r=tv,format=yuv420p")));
        assert!(args.windows(2).any(|p| p[0] == "-color_primaries" && p[1] == "bt2020"));
        assert!(args.windows(2).any(|p| p[0] == "-colorspace" && p[1] == "bt2020nc"));
        // Explicit signal tags conflict with automatic conversion tags.
        o.color_signal = ColorSignal::Bt709;
        assert!(validate_options(&o).is_err());
        o.color_signal = ColorSignal::Automatic;
        // 10-bit conversion output keeps a 10-bit chain (HEVC).
        o.preset = Preset::H265;
        o.convert_color_space = 1;
        o.output_bit_depth = 10;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].starts_with("zscale=p=bt709:t=bt709:m=bt709:r=tv,format=yuv420p10le")));
        // A LUT follows the conversion in the same chain.
        o.output_bit_depth = 0;
        o.lut = Some(lut.clone());
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let f = &p[1];
            f.starts_with("zscale=p=bt709:t=bt709:m=bt709:r=tv,format=yuv420p,lut3d=")
                && !f.contains("file:")
        }), "{args:?}");
        // Missing LUT file fails closed; LUTs need video encodes.
        let mut missing = o.clone();
        missing.lut = Some(dir.join("absent.cube"));
        assert!(build_args(&input, &dir.join("out.mp4"), &missing).is_err());
        let mut audio = o.clone();
        audio.lut = None;
        audio.preset = Preset::Wav;
        assert!(validate_options(&audio).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hdr_mastering_extends_x265_params_with_display_metadata() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-master-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H265);
        o.output_bit_depth = 10;
        o.color_signal = ColorSignal::Bt2020Pq;
        o.hdr_mastering = true;
        o.hdr_mastering_peak = 1000;
        o.hdr_max_cll = 1000;
        o.hdr_max_fall = 400;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-x265-params" && {
            let params = &p[1];
            params.contains("colorprim=9:transfer=16:colormatrix=9")
                && params.contains("master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1)")
                && params.contains("max-cll=1000,400")
        }), "{args:?}");
        // Without content levels, no max-cll is emitted.
        o.hdr_max_cll = 0;
        o.hdr_max_fall = 0;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-x265-params"
            && p[1].contains("master-display") && !p[1].contains("max-cll")));
        // Mastering is refused outside the software 10-bit PQ HEVC combo.
        o.hdr_mastering = false;
        let mut wrong = o.clone();
        wrong.hdr_mastering = true;
        wrong.output_bit_depth = 0;
        assert!(validate_options(&wrong).is_err());
        let mut wrong_preset = o.clone();
        wrong_preset.hdr_mastering = true;
        wrong_preset.preset = Preset::H264;
        wrong_preset.color_signal = ColorSignal::Automatic;
        assert!(validate_options(&wrong_preset).is_err());
        let mut bad_peak = o.clone();
        bad_peak.hdr_mastering = true;
        bad_peak.hdr_mastering_peak = 10;
        assert!(validate_options(&bad_peak).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn subtitle_burn_in_builds_escaped_track_filter() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-burn-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("movie source.mkv");
        let external = dir.join("captions: we'ird, [na].srt");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&external, b"1\n00:00:00,000 --> 00:00:01,000\nHello").unwrap();
        // Embedded burn: selected track index and default style.
        let mut o = options(Preset::H264);
        o.subtitle_burn_in = true;
        o.subtitle_stream = 1;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let f = &p[1];
            f.ends_with(":si=1:force_style='Alignment=2'") && f.contains("subtitles=filename=")
        }), "{args:?}");
        // Burned tracks are not muxed as text streams.
        assert!(!args.windows(2).any(|p| p[0] == "-map" && p[1].starts_with("0:s:")));
        // External burn reads the file through the filter with two-level
        // escaping; no second input is needed.
        let mut external_burn = o.clone();
        external_burn.external_subtitle = Some(external.clone());
        external_burn.subtitle_burn_font_size = 24;
        external_burn.subtitle_burn_margin = 40;
        external_burn.subtitle_burn_position_top = true;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &external_burn).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert_eq!(args.iter().filter(|a| *a == "-i").count(), 1);
        let expected = escape_subtitles_path(
            &fs::canonicalize(&external).unwrap().to_string_lossy());
        assert!(args.windows(2).any(|p| p[0] == "-vf" && {
            let f = &p[1];
            f.contains(&format!("subtitles=filename={expected}"))
                && f.ends_with(":force_style='Fontsize=24,MarginV=40,Alignment=6'")
        }), "expected filename {expected} in {args:?}");
        // Burn requires a video function and a track or file.
        let mut no_track = options(Preset::H264);
        no_track.subtitle_burn_in = true;
        assert!(validate_options(&no_track).is_err());
        let mut wrong_preset = options(Preset::Wav);
        wrong_preset.subtitle_burn_in = true;
        wrong_preset.subtitle_stream = 0;
        assert!(validate_options(&wrong_preset).is_err());
        let mut bad_size = o.clone();
        bad_size.subtitle_burn_font_size = 4;
        assert!(validate_options(&bad_size).is_err());
        // Missing external file fails closed.
        let mut missing = o.clone();
        missing.external_subtitle = Some(dir.join("absent.srt"));
        missing.subtitle_stream = -1;
        assert!(build_args(&input, &dir.join("out.mp4"), &missing).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn external_subtitles_mux_with_replacement_and_tagging() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-extsub-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        let external = dir.join("captions.srt");
        let replacement = dir.join("voice.wav");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&external, b"1\n00:00:00,000 --> 00:00:01,000\nHello").unwrap();
        fs::write(&replacement, b"audio").unwrap();
        // External subtitle joins as its own input and replaces the embedded
        // choice; the language/title tags apply to the muxed stream.
        let mut o = options(Preset::H264);
        o.external_subtitle = Some(external.clone());
        o.subtitle_stream = 0;
        o.subtitle_language = "eng".into();
        o.subtitle_title = "English SDH".into();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "1:s:0"));
        assert!(!args.windows(2).any(|p| p[0] == "-map" && p[1] == "0:s:0"));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:s:0" && p[1] == "language=eng"));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:s:0" && p[1] == "title=English SDH"));
        // With a replacement audio file the subtitle moves to input 2.
        let mut both = o.clone();
        both.audio_replacement = Some(replacement);
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &both).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "2:s:0"));
        // Language tags must be three letters; external needs a video preset.
        let mut bad_language = o.clone();
        bad_language.subtitle_language = "en".into();
        assert!(validate_options(&bad_language).is_err());
        bad_language.subtitle_language = "english".into();
        assert!(validate_options(&bad_language).is_err());
        bad_language.subtitle_language = "EN1".into();
        assert!(validate_options(&bad_language).is_err());
        bad_language.subtitle_language = String::new();
        bad_language.preset = Preset::Wav;
        assert!(validate_options(&bad_language).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mkv_rewrap_attaches_files_and_extraction_runs_folder_jobs() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-attach-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        let font = dir.join("Title Font.ttf");
        let data = dir.join("extra.bin");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&font, b"font-bytes").unwrap();
        fs::write(&data, b"data-bytes").unwrap();
        let mut o = options(Preset::RemuxMkv);
        o.attachment_paths = vec![font.clone(), data.clone()];
        let args: Vec<String> = build_args(&input, &dir.join("out.mkv"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-attach" && p[1].ends_with("Title Font.ttf")));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:t:0" && p[1] == "mimetype=application/x-truetype-font"));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:t:1" && p[1] == "mimetype=application/octet-stream"));
        // Attachments are an MKV-rewrap-only control.
        let mut wrong = options(Preset::H264);
        wrong.attachment_paths = vec![font.clone()];
        assert!(validate_options(&wrong).is_err());
        wrong.preset = Preset::RemuxMp4;
        assert!(validate_options(&wrong).is_err());
        // Missing attachment files fail closed.
        let mut missing = options(Preset::RemuxMkv);
        missing.attachment_paths = vec![dir.join("absent.ttf")];
        assert!(build_args(&input, &dir.join("out.mkv"), &missing).is_err());
        // The extractor command dumps attachments by original filename.
        let dump = build_attachment_args(&input).unwrap();
        let dump_text: Vec<String> = dump.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(dump_text.windows(2).any(|p| p[0] == "-dump_attachment:t" && p[1].is_empty()));
        assert!(dump_text.iter().any(|a| a.ends_with("null")));
        assert_eq!(dump_text.last().unwrap(), "-");
        assert!(build_args(&input, &dir.join("out.mkv"), &options(Preset::ExtractAttachments)).is_err());
        // Attachment folders are exclusive and collision-suffixed.
        let first = attachment_output_dir(&input, &o).unwrap();
        let second = attachment_output_dir(&input, &o).unwrap();
        assert_ne!(first, second);
        assert!(first.is_dir() && second.is_dir());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn channel_extracts_one_mono_channel_per_job() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-split-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::SplitAudio);
        o.audio_channel_extract = 1;
        o.source_audio_channels = 6;
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && p[1].contains("pan=mono|c0=1.000*c1")));
        assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "pcm_s24le"));
        assert!(!args.iter().any(|a| a == "-ac"));
        // Without an expansion channel the preset refuses to run.
        assert!(build_args(&input, &dir.join("out.wav"), &options(Preset::SplitAudio)).is_err());
        // The channel must exist in the probed source.
        o.audio_channel_extract = 6;
        assert!(build_args(&input, &dir.join("out.wav"), &o).is_err());
        // Channel outputs must not collide.
        let mut split = options(Preset::SplitAudio);
        split.audio_channel_extract = 0;
        split.source_audio_channels = 2;
        let first = output_path(&input, &split).unwrap();
        split.audio_channel_extract = 1;
        let second = output_path(&input, &split).unwrap();
        assert_ne!(first, second);
        assert!(first.to_string_lossy().ends_with("_split_audio_ch1.wav"));
        assert!(second.to_string_lossy().ends_with("_split_audio_ch2.wav"));
        // Channel extraction excludes other remix settings.
        split.audio_swap_stereo = true;
        assert!(validate_options(&split).is_err());
        split.audio_swap_stereo = false;
        split.audio_channels = 2;
        assert!(validate_options(&split).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn per_channel_remix_builds_exact_pan_filters() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-remix-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        // Stereo source: per-channel gains with default layout.
        let mut o = options(Preset::Wav);
        o.source_audio_channels = 2;
        o.audio_channel_gains = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].starts_with("pan=stereo|c0=0.000*c0|c1=1.000*c1")));
        assert!(!args.iter().any(|a| a == "-ac"));
        // Stereo swap.
        o.audio_channel_gains = [1.0; 8];
        o.audio_swap_stereo = true;
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af"
            && p[1].contains("pan=stereo|c0=1.000*c1|c1=1.000*c0")));
        // 5.1 downmix from 5.1 source keeps channel identity.
        o.audio_swap_stereo = false;
        o.audio_channels = 6;
        o.source_audio_channels = 6;
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && {
            let f = &p[1];
            f.starts_with("pan=5.1|c0=1.000*c0|c1=1.000*c1|c2=1.000*c2|c3=1.000*c3|c4=1.000*c4|c5=1.000*c5")
        }));
        // Plain stereo from 5.1 without gains keeps the simple -ac downmix.
        o.audio_channels = 2;
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(!args.iter().any(|p| p == "-af"));
        assert!(args.windows(2).any(|p| p[0] == "-ac" && p[1] == "2"));
        // With a per-channel gain the ITU pan downmix takes over.
        o.audio_channel_gains[0] = 2.0;
        let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && {
            let f = &p[1];
            f.starts_with("pan=stereo|c0=2.000*c0+0.707*c2+0.707*c4|c1=1.000*c1+0.707*c2+0.707*c5")
        }));
        assert!(!args.iter().any(|a| a == "-ac"));
        o.audio_channel_gains[0] = 1.0;
        // Unknown source channel count fails closed instead of guessing.
        o.audio_channel_gains[1] = 0.5;
        o.source_audio_channels = 0;
        assert!(build_args(&input, &dir.join("out.wav"), &o).is_err());
        // Out-of-range gain rejected.
        o.source_audio_channels = 2;
        o.audio_channel_gains[0] = 5.0;
        o.audio_channel_gains[1] = 1.0;
        assert!(validate_options(&o).is_err());
        o.audio_channel_gains[0] = f32::NAN;
        assert!(validate_options(&o).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn audio_replacement_maps_second_input_stream() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-replace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        let replacement = dir.join("voice.wav");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&replacement, b"replacement audio").unwrap();
        let mut o = options(Preset::H264);
        o.audio_replacement = Some(replacement.clone());
        o.audio_stream = 1;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        // Two inputs; the replacement is joined as input #1.
        assert_eq!(args.iter().filter(|a| *a == "-i").count(), 2);
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "1:a:1"));
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "0:v:0"));
        // Missing replacement file fails closed.
        let mut missing = o.clone();
        missing.audio_replacement = Some(dir.join("absent.wav"));
        assert!(build_args(&input, &dir.join("out.mp4"), &missing).is_err());
        // Audio-only functions and track mixing refuse replacement.
        let mut audio_only = o.clone();
        audio_only.preset = Preset::Wav;
        assert!(validate_options(&audio_only).is_err());
        let mut mixed = o.clone();
        mixed.audio_mix_secondary_stream = 0;
        assert!(validate_options(&mixed).is_err());
        // Default selection picks the replacement's first track.
        let mut first_track = o.clone();
        first_track.audio_stream = -1;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &first_track).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "1:a:0"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn measured_loudnorm_uses_pass_one_values() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-measure-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        let measured = LoudnessMeasure {
            input_i: -18.55, input_tp: -18.06, input_lra: 0.00,
            input_thresh: -28.55, target_offset: -0.05,
        };
        let mut o = options(Preset::H264);
        o.normalize_audio = true;
        o.normalization_target_lufs = -20;
        o.two_pass_audio = true;
        let args: Vec<String> = build_args_with_loudness(&input, &dir.join("out.mp4"), &o, Some(&measured)).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && {
            let f = &p[1];
            f.contains("loudnorm=I=-20:TP=-1.5:LRA=11:measured_I=-18.55:measured_TP=-18.06:measured_LRA=0.00:measured_thresh=-28.55:offset=-0.05:linear=true")
        }));
        // Without measurement, one-pass loudnorm stays as before.
        let one_pass: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(one_pass.windows(2).any(|p| p[0] == "-af"
            && p[1].contains("loudnorm=I=-20:TP=-1.5:LRA=11")
            && !p[1].contains("measured_I")));
        // Measurement command builds the analysis-only pass.
        let measure: Vec<String> = build_loudness_measure_args(&input, &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(measure.windows(2).any(|p| p[0] == "-af"
            && p[1].contains("loudnorm=I=-20:TP=-1.5:LRA=11:print_format=json")));
        assert!(measure.iter().any(|a| a == "-f" ));
        assert_eq!(measure.last().unwrap(), "-");
        // Validation refuses measurement without normalization enabled.
        let mut off = o.clone();
        off.two_pass_audio = false;
        assert!(build_loudness_measure_args(&input, &off).is_err());
        off.two_pass_audio = true;
        off.normalize_audio = false;
        assert!(validate_options(&off).is_err());
        // Parser accepts real FFmpeg output including padded string values.
        let lines: Vec<String> = [
            "[Parsed_loudnorm_0 @ 0x55e4168a0680] {",
            "\t\"input_i\" : \"-18.55\",",
            "\t\"input_tp\" : \"-18.06\",",
            "\t\"input_lra\" : \"0.00\",",
            "\t\"input_thresh\" : \"-28.55\",",
            "\t\"output_i\" : \"-19.95\",",
            "\t\"target_offset\" : \"-0.05\"",
            "}",
        ].into_iter().map(String::from).collect();
        assert_eq!(parse_loudness_measure(&lines).unwrap(), measured);
        assert!(parse_loudness_measure(&["no measurements here".to_owned()]).is_err());
        // Two-pass audio cannot mix multiple tracks before measuring.
        let mut mixed = o.clone();
        mixed.audio_stream = 0;
        mixed.audio_mix_secondary_stream = 1;
        assert!(validate_options(&mixed).is_err());
        // Video two-pass keeps the measured audio filter on its final pass.
        let mut both = o.clone();
        both.use_video_bitrate = true;
        both.two_pass = true;
        both.video_bitrate_kbps = 400;
        let passlog = dir.join("passlog");
        let second: Vec<String> = build_two_pass_args_with_loudness(&input, &dir.join("out.mp4"), &both, 2, &passlog, Some(&measured)).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(second.windows(2).any(|p| p[0] == "-af" && p[1].contains("measured_I=-18.55")));
        let first: Vec<String> = build_two_pass_args_with_loudness(&input, &dir.join("out.mp4"), &both, 1, &passlog, Some(&measured)).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(first.iter().any(|a| a == "-an"));
        // Video pass one ends in the null muxer; audio is disabled there.
        assert!(first.iter().any(|a| a == "null"));
        fs::remove_dir_all(dir).unwrap();
    }









    #[test]
    fn download_args_build_a_guarded_ytdlp_command() {
        let dir = Path::new("/tmp/dl-dir");
        let args: Vec<String> = download_args("https://example.com/v?id=1", dir, 7).unwrap()
            .into_iter().map(|value| value.to_string_lossy().into_owned()).collect();
        assert_eq!(args, vec![
            "--no-playlist".to_string(),
            "--restrict-filenames".to_string(),
            "-f".to_string(),
            "bv*+ba/b".to_string(),
            "-P".to_string(),
            "/tmp/dl-dir".to_string(),
            "-o".to_string(),
            "dl-7.%(ext)s".to_string(),
            "--".to_string(),
            "https://example.com/v?id=1".to_string(),
        ]);
        // Only http(s) URLs are accepted, and no whitespace smuggling.
        assert!(download_args("ftp://example.com/x", dir, 1).is_err());
        assert!(download_args("file:///etc/passwd", dir, 1).is_err());
        assert!(download_args("https://example.com/a b", dir, 1).is_err());
        assert!(download_args("https://example.com/a\nb", dir, 1).is_err());
    }

    #[test]
    fn ffmpeg_command_string_quotes_shell_tokens() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-cmd-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("my clip's file.mp4");
        fs::write(&input, b"fixture").unwrap();
        let o = options(Preset::H264);
        let command = ffmpeg_command_string(&input, &o).unwrap();
        // The tool, the input with quotes/spaces, and a plain flag all
        // survive a POSIX shell round trip.
        // The apostrophe inside the name uses the standard '\'' escaping.
        assert!(command.contains("my clip'\\''s file.mp4'"), "{command}");
        assert!(command.contains(" -i "), "{command}");
        assert!(command.contains("-c:v libx264"), "{command}");
        assert!(command.trim_start().starts_with("ffmpeg "), "{command}");
        // The output is the reserved final name, not a temporary.
        let output = output_path(&input, &o).unwrap();
        assert!(command.contains(&shell_quote(&output.to_string_lossy())), "{command}");
        // Plain tokens stay unquoted for readability.
        assert!(command.contains("-preset medium"), "{command}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn image_sequence_export_and_import_build_exact_args() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-imgseq-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mp4");
        fs::write(&input, b"fixture").unwrap();
        // Pattern derivation: trailing digit run becomes a padded printf
        // pattern; names without digits or entirely numeric fail.
        assert_eq!(sequence_pattern(&dir.join("clip_0001.png")).unwrap(),
            dir.join("clip_%04d.png"));
        assert_eq!(sequence_pattern(&dir.join("frame 009.jpg")).unwrap(),
            dir.join("frame %03d.jpg"));
        assert_eq!(sequence_pattern(&dir.join("clip_1.png")).unwrap(),
            dir.join("clip_%01d.png"));
        assert!(sequence_pattern(&dir.join("plain.png")).is_none());
        assert!(sequence_pattern(&dir.join("12345.png")).is_none());
        // The export name reserves a printf pattern and its first frame.
        let mut o = options(Preset::PngSequence);
        o.audio_stream = -2;
        let output = output_path(&input, &o).unwrap();
        assert_eq!(output.file_name().unwrap(), "source_png_seq_%06d.png");
        // Existing first frame forces the next free suffix.
        fs::write(dir.join("source_png_seq_000001.png"), b"frame").unwrap();
        let output = output_path(&input, &o).unwrap();
        assert_eq!(output.file_name().unwrap(), "source_png_seq_1_%06d.png");
        // PNG export: RGB pixel format, frame mapping, no audio anywhere.
        let args: Vec<String> = build_args(&input, &output, &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-c:v" && p[1] == "png"), "{args:?}");
        assert!(args.windows(2).any(|p| p[0] == "-pix_fmt" && p[1] == "rgb24"), "{args:?}");
        assert!(!args.contains(&"-b:v".to_string()) && !args.windows(2).any(|p| p[0] == "-movflags"));
        assert!(args.last().unwrap().ends_with("source_png_seq_1_%06d.png"));
        // JPEG keeps its quality flag; TIFF matches too.
        let mut jpeg = options(Preset::JpegSequence);
        jpeg.audio_stream = -2;
        let args: Vec<String> = build_args(&input, &dir.join("j_%06d.jpg"), &jpeg).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-q:v" && p[1] == "2"), "{args:?}");
        let mut tiff = options(Preset::TiffSequence);
        tiff.audio_stream = -2;
        let args: Vec<String> = build_args(&input, &dir.join("t_%06d.tif"), &tiff).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-c:v" && p[1] == "tiff"), "{args:?}");
        // The strip toggle reaches image exports as -map_metadata -1.
        let mut stripped = options(Preset::PngSequence);
        stripped.audio_stream = -2;
        stripped.strip_metadata = true;
        let args: Vec<String> = build_args(&input, &dir.join("s_%06d.png"), &stripped).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map_metadata" && p[1] == "-1"), "{args:?}");
        // Sequence import turns the numbered frame into a pattern input
        // with an explicit demuxer rate.
        let mut import = options(Preset::H264);
        import.image_sequence_import = true;
        import.sequence_framerate = 24;
        fs::write(dir.join("clip_0007.png"), b"frame").unwrap();
        let args: Vec<String> = build_args(&dir.join("clip_0007.png"), &dir.join("out.mp4"), &import).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let input_index = args.iter().position(|x| x == "-i").unwrap();
        assert_eq!(args[input_index + 1], dir.join("clip_%04d.png").to_str().unwrap());
        assert!(args.windows(2).any(|p| p[0] == "-framerate" && p[1] == "24"), "{args:?}");
        // A frame without numbers is refused at build time.
        fs::write(dir.join("plain.png"), b"frame").unwrap();
        let bad = build_args(&dir.join("plain.png"), &dir.join("out.mp4"), &import);
        assert!(bad.is_err());
        // Sequence exports refuse audio, subtitles, bitrate and depth.
        let mut with_audio = options(Preset::PngSequence);
        assert!(validate_options(&with_audio).is_err());
        with_audio.audio_stream = -2;
        assert!(validate_options(&with_audio).is_ok());
        with_audio.subtitle_stream = 0;
        assert!(validate_options(&with_audio).is_err());
        with_audio.subtitle_stream = -1;
        with_audio.use_video_bitrate = true;
        assert!(validate_options(&with_audio).is_err());
        with_audio.use_video_bitrate = false;
        with_audio.output_bit_depth = 10;
        assert!(validate_options(&with_audio).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn detection_thresholds_build_exact_filters() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-detect-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        // Defaults keep the classic filter values.
        let mut o = options(Preset::SilenceDetect);
        let args: Vec<String> = build_args(&input, &dir.join("out.txt"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && p[1] == "silencedetect=n=-50.0dB:d=0.500"), "{args:?}");
        // Custom noise floor and minimum duration reach the filter.
        o.detection_threshold_db = -30.5;
        o.detection_min_duration = 1.25;
        let args: Vec<String> = build_args(&input, &dir.join("out.txt"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-af" && p[1] == "silencedetect=n=-30.5dB:d=1.250"), "{args:?}");
        // Freeze detection keeps its own default noise floor.
        let mut freeze = options(Preset::FreezeDetect);
        let args: Vec<String> = build_args(&input, &dir.join("out.txt"), &freeze).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && p[1] == "freezedetect=n=-60.0dB:d=0.500"), "{args:?}");
        freeze.detection_threshold_db = -45.0;
        let args: Vec<String> = build_args(&input, &dir.join("out.txt"), &freeze).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && p[1] == "freezedetect=n=-45.0dB:d=0.500"), "{args:?}");
        // Black detection exposes the pixel share instead of a noise floor.
        let mut black = options(Preset::BlackDetect);
        black.detection_min_duration = 2.0;
        black.black_pixel_threshold = 27;
        let args: Vec<String> = build_args(&input, &dir.join("out.txt"), &black).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf" && p[1] == "blackdetect=d=2.000:pix_th=0.27"), "{args:?}");
        // Validation: thresholds belong to analysis functions and stay in range.
        let mut wrong_preset = options(Preset::H264);
        wrong_preset.detection_threshold_db = -30.0;
        assert!(validate_options(&wrong_preset).is_err());
        let mut out_of_range = options(Preset::SilenceDetect);
        out_of_range.detection_threshold_db = -5.0;
        assert!(validate_options(&out_of_range).is_err());
        out_of_range.detection_threshold_db = -30.0;
        out_of_range.detection_min_duration = 0.01;
        assert!(validate_options(&out_of_range).is_err());
        out_of_range.detection_min_duration = 1.0;
        out_of_range.black_pixel_threshold = 101;
        assert!(validate_options(&out_of_range).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn frame_interpolation_and_rate_mode_build_exact_args() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-finterp-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mp4");
        fs::write(&input, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.frame_rate = 50;
        o.frame_interpolation = true;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].contains("minterpolate=fps=50:mi_mode=mci:mc_mode=aobmc:vsbmc=1")), "{args:?}");
        // The rate filter is replaced, not supplemented: the whole -vf is
        // the interpolation chain.
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1] == "minterpolate=fps=50:mi_mode=mci:mc_mode=aobmc:vsbmc=1"));
        // Rational targets interpolate too.
        o.frame_rate = 0;
        o.frame_rate_numerator = 30000;
        o.frame_rate_denominator = 1001;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-vf"
            && p[1].contains("minterpolate=fps=30000/1001:mi_mode=mci")), "{args:?}");
        // Rate mode reaches the output options.
        o.frame_interpolation = false;
        o.frame_rate_numerator = 0;
        o.frame_rate = 0;
        o.fps_mode = 1;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-fps_mode" && p[1] == "cfr"));
        // VFR mode is legal without a rate conversion, on encodes and copies.
        o.fps_mode = 2;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-fps_mode" && p[1] == "vfr"));
        let mut copy = options(Preset::RemuxMov);
        copy.fps_mode = 2;
        let args: Vec<String> = build_args(&input, &dir.join("out.mov"), &copy).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-fps_mode" && p[1] == "vfr"));
        // Validation refuses the contradictions.
        let mut no_rate = options(Preset::H264);
        no_rate.frame_interpolation = true;
        assert!(validate_options(&no_rate).is_err());
        let mut vfr_rate = options(Preset::H264);
        vfr_rate.frame_rate = 30;
        vfr_rate.fps_mode = 2;
        assert!(validate_options(&vfr_rate).is_err());
        let mut audio = options(Preset::H264);
        audio.frame_rate = 30;
        audio.frame_interpolation = true;
        audio.preset = Preset::Wav;
        assert!(validate_options(&audio).is_err());
        let mut bad_mode = options(Preset::H264);
        bad_mode.fps_mode = 3;
        assert!(validate_options(&bad_mode).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn watermark_builds_overlay_graph_with_scaling_and_positions() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-wm-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mp4");
        let mark = dir.join("mark's:logo.png");
        fs::write(&input, b"fixture").unwrap();
        fs::write(&mark, b"fixture").unwrap();
        let mut o = options(Preset::H264);
        o.watermark = Some(mark.clone());
        o.source_video_width = 160;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "[vout]"));
        let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
        // 20% of the probed 160 px source width scales the mark to 32 px.
        assert!(graph.contains("[0:v]null[base];"), "{graph}");
        assert!(graph.contains(",scale=32:-1"), "{graph}");
        assert!(graph.contains("[wm];[base][wm]overlay="), "{graph}");
        // Default position: bottom-right with 2% margins.
        assert!(graph.ends_with("overlay=main_w-overlay_w-main_w*0.02:main_h-overlay_h-main_h*0.02[vout]"), "{graph}");
        // The escaped path goes through the movie filter's URL layer (the
        // graph stores the canonicalized absolute path).
        assert!(graph.contains("movie=filename=file\\"), "{graph}");
        assert!(graph.contains(r"mark\\\'s\\:logo.png,scale=32:-1"), "{graph}");
        // Opacity inserts the alpha blend after scaling.
        o.watermark_opacity = 50;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
        assert!(graph.contains(",scale=32:-1,format=rgba,colorchannelmixer=aa=0.500"), "{graph}");
        // An explicit resize width sizes the mark from the output width.
        o.target_width = 640;
        o.watermark_opacity = 100;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
        assert!(graph.contains(",scale=128:-1"), "{graph}");
        // Positions map to the grid; video filters feed the base chain.
        for (position, expression) in [
            (4u8, "overlay=(main_w-overlay_w)/2:(main_h-overlay_h)/2"),
            (0, "overlay=main_w*0.02:main_h*0.02"),
            (7, "overlay=(main_w-overlay_w)/2:main_h-overlay_h-main_h*0.02"),
        ] {
            let mut positioned = o.clone();
            positioned.target_width = 0;
            positioned.watermark_position = position;
            let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &positioned).unwrap()
                .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
            let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
            assert!(graph.contains(expression), "position {position}: {graph}");
        }
        let mut filtered = o.clone();
        filtered.target_width = 0;
        filtered.brightness = 0.5;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &filtered).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
        assert!(graph.contains("[0:v]eq=brightness=0.500"), "{graph}");
        // Missing file fails closed; unsupported combinations are refused.
        let mut missing = o.clone();
        missing.target_width = 0;
        missing.watermark = Some(dir.join("absent.png"));
        assert!(build_args(&input, &dir.join("out.mp4"), &missing).is_err());
        let mut cut = o.clone();
        cut.target_width = 0;
        cut.cut_ranges = vec![(0.0, 1.0)];
        assert!(validate_options(&cut).is_err());
        let mut audio = o.clone();
        audio.target_width = 0;
        audio.watermark = None;
        audio.preset = Preset::Wav;
        audio.cut_ranges = Vec::new();
        audio.watermark = Some(mark.clone());
        assert!(validate_options(&audio).is_err());
        let mut bad_scale = options(Preset::H264);
        bad_scale.watermark = Some(mark.clone());
        bad_scale.watermark_scale_percent = 0;
        assert!(validate_options(&bad_scale).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mov_rewrap_and_track_metadata_tags() {
        let dir = crate::media::test_temp_dir().join(format!("rust-encoder-mov-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let input = dir.join("source.mkv");
        fs::write(&input, b"fixture").unwrap();
        // MOV rewrap copies A/V streams without the MP4 faststart flag.
        let o = options(Preset::RemuxMov);
        let args: Vec<String> = build_args(&input, &dir.join("out.mov"), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "0:v?"));
        assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "0:a?"));
        assert!(args.iter().any(|a| a == "copy"));
        assert!(!args.iter().any(|a| a == "+faststart"));
        assert!(output_path(&input, &o).unwrap().to_string_lossy().ends_with("_rewrap_mov.mov"));
        // Track metadata tags the encoded output streams.
        let mut tagged = options(Preset::H264);
        tagged.video_track_title = "Main feature".into();
        tagged.audio_track_language = "fra".into();
        tagged.audio_track_title = "VF".into();
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &tagged).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:v:0" && p[1] == "title=Main feature"));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:a:0" && p[1] == "language=fra"));
        assert!(args.windows(2).any(|p| p[0] == "-metadata:s:a:0" && p[1] == "title=VF"));
        // Disabled audio skips the audio tags; invalid language rejected.
        let mut silent = tagged.clone();
        silent.audio_stream = -2;
        let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &silent).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(!args.windows(2).any(|p| p[0] == "-metadata:s:a:0"));
        let mut bad = tagged.clone();
        bad.audio_track_language = "fr".into();
        assert!(validate_options(&bad).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn merged_clip_ranges_build_concat_graph_and_validation() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-mcut-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    let mut o = options(Preset::H264);
    o.cut_ranges = vec![(0.0, 1.0), (2.0, 3.0)];
    let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone())
        .expect("filter_complex missing");
    assert!(graph.contains("[0:v:0]trim=start=0.000:end=1.000,setpts=PTS-STARTPTS[v0];"), "{graph}");
    assert!(graph.contains("[0:v:0]trim=start=2.000:end=3.000,setpts=PTS-STARTPTS[v1];"), "{graph}");
    assert!(graph.contains("[0:a:0]atrim=start=0.000:end=1.000,asetpts=PTS-STARTPTS[a0];"), "{graph}");
    assert!(graph.contains("[v0][a0][v1][a1]concat=n=2:v=1:a=1[vcut][acut];"), "{graph}");
    assert!(graph.ends_with("[acut]anull[aout]"), "{graph}");
    assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "[vout]"));
    assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "[aout]"));
    // No separate -vf/-af and no plain stream maps for the cut graph.
    assert!(!args.iter().any(|a| a == "-vf"));
    assert!(!args.iter().any(|a| a == "-af"));
    assert!(!args.windows(2).any(|p| p[0] == "-map" && p[1] == "0:v:0"));
    // Shared video filters run after the concat inside the graph.
    o.crop_width = 64;
    o.crop_height = 48;
    let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
    assert!(graph.contains("[vcut]crop=64:48:0:0[vout]"), "{graph}");
    // Audio-only merged cuts concat audio alone.
    let mut audio = options(Preset::Wav);
    audio.cut_ranges = vec![(0.0, 1.0), (2.0, 3.0)];
    let args: Vec<String> = build_args(&input, &dir.join("out.wav"), &audio).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
    assert!(graph.contains("[a0][a1]concat=n=2:v=0:a=1[acut];"), "{graph}");
    assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "[aout]"));
    // Disabled audio exports video-only segments.
    let mut silent = o.clone();
    silent.cut_ranges = vec![(0.0, 1.0)];
    silent.crop_width = 0;
    silent.crop_height = 0;
    silent.audio_stream = -2;
    let args: Vec<String> = build_args(&input, &dir.join("out.mp4"), &silent).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let graph = args.windows(2).find(|p| p[0] == "-filter_complex").map(|p| p[1].clone()).unwrap();
    assert!(graph.contains("concat=n=1:v=1:a=0[vcut];"), "{graph}");
    // Cut exports get a distinct output name.
    let output = output_path(&input, &silent).unwrap();
    assert!(output.to_string_lossy().ends_with("_h264_cut.mp4"), "{}", output.display());
    // Validation refuses the unsupported combinations.
    let mut copy = options(Preset::RemuxMkv);
    copy.cut_ranges = vec![(0.0, 1.0)];
    assert!(validate_options(&copy).is_err());
    let mut subs = options(Preset::H264);
    subs.cut_ranges = vec![(0.0, 1.0)];
    subs.subtitle_stream = 0;
    assert!(validate_options(&subs).is_err());
    subs.subtitle_stream = -1;
    subs.subtitle_burn_in = true;
    assert!(validate_options(&subs).is_err());
    subs.subtitle_burn_in = false;
    subs.audio_replacement = Some(dir.join("voice.wav"));
    assert!(validate_options(&subs).is_err());
    subs.audio_replacement = None;
    subs.two_pass = true;
    subs.use_video_bitrate = true;
    assert!(validate_options(&subs).is_err());
    subs.two_pass = false;
    subs.start_seconds = 0.5;
    assert!(validate_options(&subs).is_err());
    subs.start_seconds = 0.0;
    subs.cut_ranges = vec![(1.0, 0.5)];
    assert!(validate_options(&subs).is_err());
    subs.cut_ranges = (0..65).map(|i| (f64::from(i), f64::from(i) + 1.0)).collect();
    assert!(validate_options(&subs).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_video_presets_emit_verified_ffmpeg_encoders() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-catalog-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    // Encoder pairs verified against the bundled FFmpeg build.
    let cases: [(Preset, &[(&str, &str)]); 24] = [
        (Preset::H266, &[("-c:v", "libvvenc"), ("-pix_fmt", "yuv420p10le")]),
        (Preset::Vp8, &[("-c:v", "libvpx"), ("-row-mt", "1")]),
        (Preset::Dnxhd, &[("-c:v", "dnxhd"), ("-pix_fmt", "yuv422p"), ("-b:v", "4000k")]),
        (Preset::CineForm, &[("-c:v", "cfhd"), ("-pix_fmt", "yuv422p10")]),
        (Preset::Hap, &[("-c:v", "hap"), ("-chunks", "4")]),
        (Preset::QtAnimation, &[("-c:v", "qtrle")]),
        (Preset::Uncompressed, &[("-c:v", "rawvideo"), ("-pix_fmt", "uyvy422"), ("-vtag", "2vuy")]),
        (Preset::Mpeg1, &[("-c:v", "mpeg1video")]),
        (Preset::Mpeg2, &[("-c:v", "mpeg2video")]),
        (Preset::Mjpeg, &[("-c:v", "mjpeg")]),
        (Preset::Theora, &[("-c:v", "libtheora")]),
        (Preset::Wmv, &[("-c:v", "wmv2")]),
        (Preset::Xvid, &[("-c:v", "libxvid")]),
        (Preset::Dv, &[("-c:v", "dvvideo"), ("-b:v", "25000k"), ("-pix_fmt", "yuv411p")]),
        (Preset::Ffv1, &[("-c:v", "ffv1"), ("-level", "3")]),
        (Preset::AvcIntra, &[("-c:v", "libx264"), ("-avcintra-class", "100"), ("-b:v", "100M")]),
        (Preset::XdcamHd422, &[("-c:v", "mpeg2video"), ("-pix_fmt", "yuv422p"), ("-b:v", "50000k")]),
        (Preset::XdcamHd35, &[("-c:v", "mpeg2video"), ("-pix_fmt", "yuv420p"), ("-b:v", "35000k")]),
        (Preset::Bluray, &[("-c:v", "libx264"), ("-level", "4.1")]),
        (Preset::Dvd, &[("-c:v", "mpeg2video"), ("-aspect", "16:9")]),
        (Preset::Xavc, &[("-c:v", "libx264"), ("-g", "0"), ("-pix_fmt", "yuv422p10le")]),
        (Preset::XavcLongGop, &[("-c:v", "libx264"), ("-profile:v", "high"), ("-g", "12")]),
        (Preset::H264, &[("-c:v", "libx264")]),
        (Preset::Vp9, &[("-c:v", "libvpx-vp9")]),
    ];
    for (preset, expected) in cases {
        let mut o = options(preset);
        if preset == Preset::Dnxhd { o.use_video_bitrate = true; }
        let args: Vec<String> = build_args(&input, &dir.join(format!("out-{:?}.bin", preset)), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        for &(flag, value) in expected {
            assert!(args.windows(2).any(|p| p[0] == flag && p[1] == value),
                "{preset:?} missing {flag} {value}: {args:?}");
        }
    }
    // DV/DVD force the NTSC frame size; Blu-ray carries the compat string.
    let o = options(Preset::Dv);
    let args: Vec<String> = build_args(&input, &dir.join("dv.mov"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    assert!(args.iter().any(|a| a.contains("scale=720:480")), "{args:?}");
    let o = options(Preset::Bluray);
    let args: Vec<String> = build_args(&input, &dir.join("bd.mkv"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    assert!(args.iter().any(|a| a.contains("bluray-compat=1")), "{args:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn catalog_audio_presets_emit_verified_encoders() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-audio-cat-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    let cases = [
        (Preset::Aiff, "pcm_s24be"),
        (Preset::Alac, "alac"),
        (Preset::Ac3, "ac3"),
        (Preset::Vorbis, "libvorbis"),
        (Preset::Eac3, "eac3"),
        (Preset::TrueHd, "truehd"),
    ];
    for (preset, encoder) in cases {
        let o = options(preset);
        let args: Vec<String> = build_args(&input, &dir.join(format!("out-{:?}.bin", preset)), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == encoder),
            "{preset:?} missing {encoder}: {args:?}");
    }
    // TrueHD is experimental and needs -strict -2; lossy formats carry -b:a.
    let o = options(Preset::TrueHd);
    let args: Vec<String> = build_args(&input, &dir.join("thd.bin"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    assert!(args.windows(2).any(|p| p[0] == "-strict" && p[1] == "-2"), "{args:?}");
    let o = options(Preset::Ac3);
    let args: Vec<String> = build_args(&input, &dir.join("ac3.bin"), &o).unwrap()
        .into_iter().map(|x| x.to_string_lossy().into_owned()).collect();
    assert!(args.windows(2).any(|p| p[0] == "-b:a" && p[1] == "192k"), "{args:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn audio_codec_override_selects_encoder_and_container_default() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-acodec-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    let run = |preset: Preset, codec: AudioCodec, name: &str| -> Vec<String> {
        let mut o = options(preset);
        o.audio_codec = codec;
        build_args(&input, &dir.join(name), &o).unwrap()
            .into_iter().map(|x| x.to_string_lossy().into_owned()).collect()
    };
    // Auto keeps the container-safe default: AAC for MP4, Opus for WebM,
    // PCM for the MXF broadcast wrappers.
    let args = run(Preset::H264, AudioCodec::Auto, "a.mp4");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "aac"), "{args:?}");
    let args = run(Preset::Vp8, AudioCodec::Auto, "b.webm");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "libopus"), "{args:?}");
    let args = run(Preset::Xavc, AudioCodec::Auto, "c.mxf");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "pcm_s16le"), "{args:?}");
    // Explicit overrides replace the default encoder.
    let args = run(Preset::H264, AudioCodec::Vorbis, "d.mp4");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "libvorbis"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-b:a" && p[1] == "192k"), "{args:?}");
    // Copy bypasses the encoder; None drops the audio entirely.
    let args = run(Preset::H264, AudioCodec::Copy, "e.mp4");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "copy"), "{args:?}");
    let args = run(Preset::H264, AudioCodec::None, "f.mp4");
    assert!(args.contains(&"-an".to_string()), "{args:?}");
    // Copy/None cannot carry audio processing.
    let mut o = options(Preset::H264);
    o.audio_codec = AudioCodec::Copy;
    o.audio_gain_db = 3.0;
    assert!(validate_options(&o).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stream_copy_functions_build_copy_commands() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-copyfn-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    let to_text = |args: Vec<OsString>| -> Vec<String> {
        args.into_iter().map(|x| x.to_string_lossy().into_owned()).collect()
    };
    // Rewrap copies everything into the new container by default.
    let o = options(Preset::Rewrap);
    let args = to_text(build_args(&input, &dir.join("r.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "0"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-c" && p[1] == "copy"), "{args:?}");
    // An explicit audio codec re-encodes only the audio.
    let mut o = options(Preset::Rewrap);
    o.audio_codec = AudioCodec::Mp3;
    let args = to_text(build_args(&input, &dir.join("r2.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-c:v" && p[1] == "copy"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "libmp3lame"), "{args:?}");
    // Conform is a lossless pass-through; a target rate is refused.
    let o = options(Preset::Conform);
    let args = to_text(build_args(&input, &dir.join("c.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-c" && p[1] == "copy"), "{args:?}");
    let mut o = options(Preset::Conform);
    o.frame_rate = 25;
    assert!(build_args(&input, &dir.join("c2.mkv"), &o).is_err());
    // Replace audio copies the video and encodes the replacement track.
    let replacement = dir.join("voice.wav");
    fs::write(&replacement, b"audio").unwrap();
    let mut o = options(Preset::ReplaceAudio);
    o.audio_replacement = Some(replacement.clone());
    let args = to_text(build_args(&input, &dir.join("p.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-c:v" && p[1] == "copy"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-c:a" && p[1] == "aac"), "{args:?}");
    assert!(args.contains(&replacement.to_string_lossy().into_owned()), "{args:?}");
    // The function refuses to run without a replacement file.
    let o = options(Preset::ReplaceAudio);
    assert!(validate_options(&o).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cut_builds_stream_copy_command_with_trim() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-cut-{:?}", std::thread::current().id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mkv");
    fs::write(&input, b"fixture").unwrap();
    let to_text = |args: Vec<OsString>| -> Vec<String> {
        args.into_iter().map(|x| x.to_string_lossy().into_owned()).collect()
    };
    // Cut copies every stream unchanged: map 0, copy, metadata and chapters.
    let o = options(Preset::Cut);
    let args = to_text(build_args(&input, &dir.join("out.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-map" && p[1] == "0"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-c" && p[1] == "copy"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-map_metadata" && p[1] == "0"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-map_chapters" && p[1] == "0"), "{args:?}");
    assert!(!args.iter().any(|a| a == "-c:v" || a == "-c:a"), "{args:?}");
    // The shared -ss/-t trim args apply to stream copy as well.
    let mut o = o;
    o.start_seconds = 1.0;
    o.end_seconds = 3.0;
    let args = to_text(build_args(&input, &dir.join("out.mkv"), &o).unwrap());
    assert!(args.windows(2).any(|p| p[0] == "-ss" && p[1] == "1.000"), "{args:?}");
    assert!(args.windows(2).any(|p| p[0] == "-t" && p[1] == "2.000"), "{args:?}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cut_rejects_processing_options() {
    // Audio processing cannot apply to a stream copy.
    let mut o = options(Preset::Cut);
    o.audio_gain_db = 3.0;
    let err = validate_options(&o).unwrap_err();
    assert!(err.contains("Audio processing requires an encoding preset"), "{err}");

    // Video filters cannot apply to a stream copy.
    let mut o = options(Preset::Cut);
    o.deinterlace = true;
    let err = validate_options(&o).unwrap_err();
    assert!(err.contains("Video filters require a video-encoding function"), "{err}");

    // Subtitle burn-in cannot apply to a stream copy.
    let mut o = options(Preset::Cut);
    o.subtitle_burn_in = true;
    o.external_subtitle = Some(PathBuf::from("sub.srt"));
    let err = validate_options(&o).unwrap_err();
    assert!(err.contains("Subtitle burn-in requires a video encoding function"), "{err}");

    // The fixed copy command ignores an audio codec override.
    let mut o = options(Preset::Cut);
    o.audio_codec = AudioCodec::Aac;
    let err = validate_options(&o).unwrap_err();
    assert!(err.contains("audio codec override"), "{err}");

    // A plain Cut with defaults is valid.
    assert!(validate_options(&options(Preset::Cut)).is_ok());
}

#[test]
fn cut_output_path_and_tag_differ_from_rewrap() {
    let dir = crate::media::test_temp_dir().join(format!("rust-encoder-cut-tags-{:?}", std::thread::current().id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mp4");
    fs::write(&input, b"fixture").unwrap();
    let mut cut = options(Preset::Cut);
    cut.output_dir = Some(dir.clone());
    let mut rewrap = options(Preset::Rewrap);
    rewrap.output_dir = Some(dir.clone());
    let cut_path = output_path(&input, &cut).unwrap();
    let rewrap_path = output_path(&input, &rewrap).unwrap();
    assert_ne!(cut_path, rewrap_path);
    assert!(cut_path.to_string_lossy().ends_with("_cut.mkv"));
    assert!(rewrap_path.to_string_lossy().ends_with("_rewrap.mkv"));
    assert_eq!(tag(Preset::Cut), "cut");
    assert_eq!(tag(Preset::Rewrap), "rewrap");
    let _ = fs::remove_file(&input);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn broadcast_presets_refuse_unsupported_subtitle_muxing() {
    // MXF/AVI/WMV/MPG/Ogg outputs cannot carry subtitle streams
    // (verified against the bundled FFmpeg muxers).
    for preset in [Preset::Xavc, Preset::XavcLongGop, Preset::AvcIntra,
        Preset::XdcamHd422, Preset::XdcamHd35, Preset::Xvid, Preset::Wmv,
        Preset::Mpeg1, Preset::Mpeg2, Preset::Dvd, Preset::Theora] {
        let mut o = options(preset);
        o.subtitle_stream = 0;
        let err = validate_options(&o).unwrap_err();
        assert!(err.contains("cannot contain a subtitle stream"), "{preset:?}: {err}");
    }
    // MKV/MOV/MP4/WebM outputs keep muxing subtitles.
    for preset in [Preset::Bluray, Preset::Ffv1, Preset::CineForm, Preset::H266,
        Preset::Vp8, Preset::Dnxhd] {
        let mut o = options(preset);
        if preset == Preset::Dnxhd { o.use_video_bitrate = true; }
        o.subtitle_stream = 0;
        assert!(validate_options(&o).is_ok(), "{preset:?}");
    }
    // Burn-in renders pixels and stays available everywhere.
    let mut o = options(Preset::Xavc);
    o.subtitle_stream = 0;
    o.subtitle_burn_in = true;
    o.external_subtitle = Some(PathBuf::from("sub.srt"));
    assert!(validate_options(&o).is_ok());
}

#[test]
fn dnxhd_requires_target_bitrate() {
    let o = options(Preset::Dnxhd);
    let err = validate_options(&o).unwrap_err();
    assert!(err.contains("DNxHD"), "{err}");
    let mut o = options(Preset::Dnxhd);
    o.use_video_bitrate = true;
    assert!(validate_options(&o).is_ok());
}

#[test]
fn gpu_auto_adds_no_hwaccel() {
    let dir = crate::media::test_temp_dir().join(format!("gpu-auto-{:?}", std::thread::current().id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mp4");
    fs::write(&input, b"fixture").unwrap();
    let output = dir.join("out.mp4");
    let o = options(Preset::H264);
    let args = build_args(&input, &output, &o).unwrap();
    assert!(!args.iter().any(|a| a.to_string_lossy() == "-hwaccel"),
        "Auto must not add -hwaccel");
    assert!(!args.iter().any(|a| a.to_string_lossy() == "-hwaccel_output_format"),
        "Auto must not add -hwaccel_output_format");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn gpu_decoding_inserts_hwaccel_before_input() {
    let dir = crate::media::test_temp_dir().join(format!("gpu-hwaccel-{:?}", std::thread::current().id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mp4");
    fs::write(&input, b"fixture").unwrap();
    let output = dir.join("out.mp4");
    let mut o = options(Preset::H264);
    o.output_dir = Some(dir.clone());
    o.gpu_decoding = GpuAccel::Cuda;
    let args = build_args(&input, &output, &o).unwrap();
    let mut input_idx = None;
    let mut hwaccel_idx = None;
    for (i, a) in args.iter().enumerate() {
        if a.to_string_lossy() == "-i" { input_idx = Some(i); }
        if a.to_string_lossy() == "-hwaccel" { hwaccel_idx = Some(i); }
    }
    let input_idx = input_idx.expect("-i present");
    let hwaccel_idx = hwaccel_idx.expect("-hwaccel present");
    assert_eq!(hwaccel_idx, input_idx - 2, "-hwaccel must immediately precede -i");
    assert_eq!(args[hwaccel_idx + 1].to_string_lossy(), "cuda");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn gpu_decoding_and_filtering_add_hwaccel_output_format() {
    let dir = crate::media::test_temp_dir().join(format!("gpu-format-{:?}", std::thread::current().id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("source.mp4");
    fs::write(&input, b"fixture").unwrap();
    let output = dir.join("out.mp4");
    let mut o = options(Preset::H264);
    o.output_dir = Some(dir.clone());
    o.gpu_decoding = GpuAccel::Cuda;
    o.gpu_filtering = GpuAccel::Cuda;
    let args = build_args(&input, &output, &o).unwrap();
    let mut found_output_format = false;
    for (i, a) in args.iter().enumerate() {
        if a.to_string_lossy() == "-hwaccel_output_format" {
            found_output_format = true;
            assert_eq!(args[i + 1].to_string_lossy(), "cuda");
        }
    }
    assert!(found_output_format, "-hwaccel_output_format cuda expected");
    let _ = fs::remove_dir_all(dir);
}

}
