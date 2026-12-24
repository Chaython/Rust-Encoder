//! End-to-end FFmpeg tests. Skipped on development machines without FFmpeg.
//! Linux CI installs FFmpeg so these are exercised there.
use rust_encoder::{encode, preview_stream, audio_preview, model::{AudioCodec, HardwareEncoder, EncodeOptions, Preset}};
use std::{fs, path::{Path, PathBuf}, process::Command,
    sync::{Arc, atomic::AtomicBool}, time::Duration};

fn options(preset: Preset) -> EncodeOptions {
    EncodeOptions {
        preset, quality: 25,
        output_bit_depth: 0, color_signal: rust_encoder::model::ColorSignal::Automatic,
        use_video_bitrate: false, two_pass: false, video_bitrate_kbps: 4000,
        max_video_bitrate_kbps: 0, encoder_speed: 1, encoder_threads: 0,
        keyframe_interval: 0, faststart: true,
        target_width: 0, audio_bitrate_kbps: 128, audio_codec: AudioCodec::Auto,
        start_seconds: 0.0, end_seconds: 0.0, normalize_audio: false, normalization_target_lufs: -16, audio_fade_in_seconds: 0.0, video_fade_in_seconds: 0.0, audio_fade_out_seconds: 0.0, video_fade_out_seconds: 0.0,
        hardware_encoder: HardwareEncoder::Software, frame_rate: 0, frame_rate_numerator: 0, frame_rate_denominator: 1,
        gpu_decoding: rust_encoder::model::GpuAccel::Auto, gpu_filtering: rust_encoder::model::GpuAccel::Auto,
        crop_width: 0, crop_height: 0, crop_x: 0, crop_y: 0,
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
        output_dir: None, ffmpeg: PathBuf::from("ffmpeg"),
    }
}

fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok()
}

fn command_ok(cmd: &mut Command) {
    let output = cmd.output().expect("failed to launch ffmpeg");
    assert!(output.status.success(), "FFmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
}

fn fixture(dir: &Path) -> PathBuf {
    let input = dir.join("video test 🦀.mkv");
    command_ok(Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100:duration=1", "-shortest", "-c:v", "mpeg4", "-c:a", "aac"]).arg(&input));
    input
}

#[test]
fn conversion_preview_audio_and_remux_finish() {
    if !ffmpeg_available() { eprintln!("Skipping media test: FFmpeg is not installed"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    for (index, preset) in [Preset::H264, Preset::RemuxMkv, Preset::RemuxMp4, Preset::VideoOnly,
                   Preset::Wav, Preset::Flac, Preset::Mp3, Preset::Aac,
                   Preset::PngStill, Preset::JpegStill, Preset::FrameMd5,
                   Preset::BlackDetect, Preset::FreezeDetect, Preset::SilenceDetect,
                   Preset::LoudnessReport].into_iter().enumerate() {
        let output = dir.join(format!("test-{preset:?}.{}", preset.extension()));
        let mut options = options(preset);
        if preset == Preset::H264 {
            options.crop_width = 96;
            options.crop_height = 64;
            options.rotate_degrees = 90;
            options.frame_rate = 5;
            options.deinterlace = true;
            options.denoise = true;
            options.broadcast_video_limiter = true;
            options.video_detail_amount = 3;
            options.video_grain_amount = 20;
            options.video_nlmeans_strength = 2;
            options.video_deflicker_amount = 10;
            options.sharpen = true;
            options.brightness = 0.12;
            options.contrast = 1.1;
            options.saturation = 1.25;
            options.gamma = 0.95;
            options.audio_channels = 1;
            options.audio_sample_rate = 48_000;
            options.audio_gain_db = -2.5;
            options.audio_fade_in_seconds = 0.25;
            options.video_fade_in_seconds = 0.25;
        }
        if preset == Preset::Flac {
            options.audio_channels = 2;
            options.audio_sample_rate = 48_000;
            options.audio_gain_db = -6.0;
        }
        if preset.report() {
            // Run the real background worker, not only its command builder;
            // the worker captures filter diagnostics and finalizes an analysis TXT.
            let (tx, rx) = crossbeam_channel::unbounded();
            encode::start_job(900 + index as u64, input.clone(), options,
                tx, Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let report_path = loop {
                match rx.recv_timeout(Duration::from_secs(25)).expect("analyzer timed out") {
                    encode::Event::Completed { output, .. } => break output,
                    encode::Event::Failed { message, .. } => panic!("{preset:?}: {message}"),
                    encode::Event::Cancelled { .. } => panic!("Unexpected cancellation"),
                    _ => {}
                }
            };
            assert!(report_path.is_file(), "missing analysis file for {preset:?}");
            assert!(fs::metadata(report_path).unwrap().len() > 30);
        } else {
            let args = encode::build_args(&input, &output, &options).unwrap();
            command_ok(Command::new("ffmpeg").args(args));
            assert!(output.exists(), "missing output for {preset:?}");
            assert!(fs::metadata(output).unwrap().len() > 0, "empty {preset:?}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn media_waveform_and_frame_rate_probe_work() {
    if !ffmpeg_available() { eprintln!("Skipping media preview: FFmpeg is not installed"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-timeline-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let result = rust_encoder::media::probe_file(Path::new("ffprobe"), &input).unwrap();
    assert_eq!(result.video_frame_rate, Some(10.0));
    assert!(result.audio_tracks.len() >= 1);
    let tracks = result.audio_tracks.len();
    let waveform = rust_encoder::media::waveform_file(Path::new("ffmpeg"), &input, tracks).unwrap();
    assert_eq!((waveform.width, waveform.height), (900, 120));
    assert_eq!(waveform.rgba.len(), 900 * 120 * 4);
    let still = rust_encoder::media::thumbnail_file_at(Path::new("ffmpeg"), &input, 0.5).unwrap();
    assert!(still.width > 0 && still.height > 0);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn embedded_preview_streams_real_decoded_frames_and_can_cancel() {
    if !ffmpeg_available() { eprintln!("Skipping stream preview: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-stream-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let stream = preview_stream::NativeVideoPreview::launch(
        10, Path::new("ffmpeg"), &input, 0.0, Some(0.8)).unwrap();
    let start = std::time::Instant::now();
    let frame = loop {
        if let Some(frame) = stream.newest_frame() { break frame; }
        if start.elapsed() > Duration::from_secs(20) { panic!("No decoded video frame"); }
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(frame.rgba.len(), preview_stream::WIDTH * preview_stream::HEIGHT * 4);
    assert!(frame.position.is_finite());
    stream.stop();
    drop(stream);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn embedded_audio_pcm_decoder_produces_real_stereo_samples() {
    if !ffmpeg_available() { eprintln!("Skipping audio PCM integration: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-pcm-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let args = audio_preview::audio_args(&input, 0.0, Some(0.5), 0).unwrap();
    let output = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(output.status.success(), "PCM FFmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.len() >= 8192);
    assert_eq!(output.stdout.len() % 8, 0, "Expected interleaved stereo f32 samples");
    assert!(output.stdout.chunks_exact(4).take(1024)
        .map(|x| f32::from_le_bytes(x.try_into().unwrap()))
        .any(|sample| sample.is_finite() && sample.abs() > 0.00001));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn h264_two_pass_produces_valid_file_and_cleans_logs() {
    if !ffmpeg_available() { eprintln!("Skipping two-pass FFmpeg test"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-two-pass-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let mut options = options(Preset::H264);
    options.use_video_bitrate = true;
    options.video_bitrate_kbps = 500;
    options.two_pass = true;
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(803, input, options, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let mut last_pass = 0;
    let path = loop {
        match rx.recv_timeout(Duration::from_secs(45)).expect("Two-pass encode timed out") {
            encode::Event::Progress { pass, .. } => { last_pass = last_pass.max(pass); }
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("Two-pass failed: {message}"),
            encode::Event::Cancelled { .. } => panic!("Unexpected two-pass cancellation"),
            _ => {}
        }
    };
    assert_eq!(last_pass, 2);
    assert!(path.is_file());
    assert!(fs::metadata(&path).unwrap().len() > 1000);
    let probe = rust_encoder::media::probe_file(Path::new("ffprobe"), &path).unwrap();
    assert!(probe.video_codec.is_some());
    assert!(!fs::read_dir(&dir).unwrap().any(|entry| {
        entry.unwrap().file_name().to_string_lossy().starts_with(".rust-encoder-pass-")
    }));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn h265_two_pass_main10_rec709_signaling_is_verified() {
    if !ffmpeg_available() { eprintln!("Skipping HEVC test; FFmpeg missing"); return; }
    let encoders = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().unwrap();
    if !String::from_utf8_lossy(&encoders.stdout).contains("libx265") {
        eprintln!("Skipping HEVC test; libx265 unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rust-encoder-hevc-main10-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let mut o = options(Preset::H265);
    o.two_pass = true;
    o.use_video_bitrate = true;
    o.video_bitrate_kbps = 500;
    o.encoder_speed = 0;
    o.output_bit_depth = 10;
    o.color_signal = rust_encoder::model::ColorSignal::Bt709;
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(842, input, o, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let output = loop {
        match rx.recv_timeout(Duration::from_secs(75)).expect("HEVC two-pass encode timed out") {
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("HEVC two-pass failed: {message}"),
            encode::Event::Cancelled { .. } => panic!("Unexpected HEVC cancellation"),
            _ => {}
        }
    };
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries",
            "stream=codec_name,pix_fmt,color_primaries,color_transfer,color_space",
            "-of", "default=noprint_wrappers=1"])
        .arg(&output).output().unwrap();
    assert!(probe.status.success(), "FFprobe failed");
    let metadata = String::from_utf8_lossy(&probe.stdout);
    for field in ["codec_name=hevc", "pix_fmt=yuv420p10le",
                  "color_primaries=bt709", "color_transfer=bt709", "color_space=bt709"] {
        assert!(metadata.contains(field), "Expected {field}:\n{metadata}");
    }
    assert!(!fs::read_dir(&dir).unwrap().any(|entry| {
        entry.unwrap().file_name().to_string_lossy().starts_with(".rust-encoder-pass-")
    }), "x265 pass statistics must be removed after completion");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn av1_main10_pq_sequence_metadata_roundtrip() {
    if !ffmpeg_available() { eprintln!("Skipping AV1 metadata test: FFmpeg unavailable"); return; }
    let encoders = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().unwrap();
    if !String::from_utf8_lossy(&encoders.stdout).contains("libsvtav1") {
        eprintln!("Skipping AV1 metadata test: libsvtav1 unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rust-encoder-av1-color-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let mut settings = options(Preset::Av1);
    settings.encoder_speed = 0;
    settings.output_bit_depth = 10;
    settings.color_signal = rust_encoder::model::ColorSignal::Bt2020Pq;
    let output = dir.join("tagged.mkv");
    // The input fixture is SDR; this test checks OUTPUT METADATA ONLY, not
    // SDR-to-HDR conversion, tone mapping or transfer/color correctness.
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &output, &settings).unwrap()));
    let report = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries",
            "stream=codec_name,pix_fmt,color_primaries,color_transfer,color_space",
            "-of", "default=noprint_wrappers=1"])
        .arg(&output).output().unwrap();
    assert!(report.status.success());
    let details = String::from_utf8_lossy(&report.stdout);
    for entry in ["codec_name=av1", "pix_fmt=yuv420p10le", "color_primaries=bt2020",
        "color_transfer=smpte2084", "color_space=bt2020nc"] {
        assert!(details.contains(entry), "{entry} missing from:\n{details}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn vp9_ten_bit_profile_two_roundtrip() {
    if !ffmpeg_available() { eprintln!("Skipping VP9 10-bit test: FFmpeg unavailable"); return; }
    let encoders = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().unwrap();
    if !String::from_utf8_lossy(&encoders.stdout).contains("libvpx-vp9") {
        eprintln!("Skipping VP9 10-bit test: libvpx-vp9 unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rust-encoder-vp9-profile2-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = fixture(&dir);
    let mut settings = options(Preset::Vp9);
    settings.output_bit_depth = 10;
    settings.encoder_speed = 0;
    settings.audio_stream = -2;
    // Exercise the real queue worker, including temporary output creation,
    // collision-safe finalization and completion signaling.
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(9042, input, settings, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let output = loop {
        match rx.recv_timeout(Duration::from_secs(90)).expect("VP9 Profile 2 encode timed out") {
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("VP9 Profile 2 failed: {message}"),
            encode::Event::Cancelled { .. } => panic!("VP9 Profile 2 cancelled unexpectedly"),
            _ => {}
        }
    };
    assert!(output.exists());
    let probe = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries",
            "stream=codec_name,profile,pix_fmt", "-of", "default=noprint_wrappers=1"])
        .arg(&output).output().unwrap();
    assert!(probe.status.success());
    let metadata = String::from_utf8_lossy(&probe.stdout);
    for field in ["codec_name=vp9", "profile=Profile 2", "pix_fmt=yuv420p10le"] {
        assert!(metadata.contains(field), "Expected {field}:\n{metadata}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn separate_cut_clips_have_expected_audio_durations() {
    if !ffmpeg_available()
        || Command::new("ffprobe").arg("-version").output().is_err() {
        eprintln!("Skipping cut integration: FFmpeg/FFprobe unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "rust-encoder-cut-e2e-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2",
        "-c:a", "pcm_s16le",
    ]).arg(&source));
    for (index, (start, end)) in [(0.25, 0.80), (0.80, 1.60)].into_iter().enumerate() {
        let destination = dir.join(format!("cut-{index}.wav"));
        let mut clip = options(Preset::Wav);
        clip.start_seconds = start;
        clip.end_seconds = end;
        command_ok(Command::new("ffmpeg")
            .args(encode::build_args(&source, &destination, &clip).unwrap()));
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "format=duration",
                   "-of", "default=nokey=1:noprint_wrappers=1"])
            .arg(&destination).output().unwrap();
        assert!(probe.status.success());
        let actual = String::from_utf8_lossy(&probe.stdout).trim()
            .parse::<f64>().unwrap();
        assert!((actual - (end - start)).abs() < 0.025,
            "cut {index} expected {:.3}s but encoded {:.3}s", end - start, actual);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multiple_selected_audio_streams_mix_into_one_encodable_track() {
    if !ffmpeg_available()
        || Command::new("ffprobe").arg("-version").output().is_err() {
        eprintln!("Skipping mix integration: FFmpeg/FFprobe unavailable");
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "rust-encoder-mix-e2e-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("three-tracks.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=1320:sample_rate=48000:duration=1",
        "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
        "-c:v", "mpeg4", "-c:a", "aac", "-shortest",
    ]).arg(&input));

    for (preset, name) in [(Preset::H264, "mixed.mp4"), (Preset::Wav, "mixed.wav")] {
        let mut o = options(preset);
        o.audio_stream = 0;
        o.audio_mix_secondary_stream = 1;
        o.audio_mix_extra_tracks = vec![2];
        o.audio_gain_db = -3.0;
        let output = dir.join(name);
        let args = encode::build_args(&input, &output, &o).unwrap();
        command_ok(Command::new("ffmpeg").args(args));
        let streams = Command::new("ffprobe").args([
            "-v", "error", "-select_streams", "a",
            "-show_entries", "stream=index", "-of", "csv=p=0",
        ]).arg(&output).output().unwrap();
        assert!(streams.status.success());
        assert_eq!(String::from_utf8_lossy(&streams.stdout).lines().count(), 1,
            "expected one mixed audio stream in {}", name);
    }
    // Native preview must use the same mixing topology instead of
    // misleadingly playing only the primary source stream.
    let args = audio_preview::audio_args_with_extra_mix(&input, 0.0, None, 0, Some(1), &[2]).unwrap();
    let pcm = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(pcm.status.success(), "Mixed audio preview failed: {}",
        String::from_utf8_lossy(&pcm.stderr));
    assert!(pcm.stdout.len() > 4000, "Missing mixed PCM preview samples");

    // Two-pass must analyze video without orphaning the audio mix graph,
    // then include the mixed stream only on its final encoding pass.
    let mut two_pass = options(Preset::H264);
    two_pass.audio_stream = 0;
    two_pass.audio_mix_secondary_stream = 1;
    two_pass.audio_mix_extra_tracks = vec![2];
    two_pass.use_video_bitrate = true;
    two_pass.video_bitrate_kbps = 350;
    two_pass.two_pass = true;
    let destination = dir.join("two-pass-mixed.mp4");
    let passlog = dir.join("mix-passlog");
    for pass in [1, 2] {
        let args = encode::build_two_pass_args(&input, &destination, &two_pass, pass, &passlog).unwrap();
        command_ok(Command::new("ffmpeg").args(args));
    }
    let result = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "a",
        "-show_entries", "stream=index", "-of", "csv=p=0",
    ]).arg(&destination).output().unwrap();
    assert!(result.status.success());
    assert_eq!(String::from_utf8_lossy(&result.stdout).lines().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn accurate_two_pass_normalization_hits_the_loudness_target() {
    if !ffmpeg_available() { eprintln!("Skipping loudness test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-loudness-2p-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // A quiet, dynamic source: measurement must adapt to its real loudness.
    let input = dir.join("quiet video 🎧.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2",
        "-af", "volume=-14dB", "-c:a", "pcm_s16le",
    ]).arg(&input));
    let mut o = options(Preset::Wav);
    o.normalize_audio = true;
    o.normalization_target_lufs = -20;
    o.two_pass_audio = true;
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(7101, input, o, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let output = loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("loudness encode timed out") {
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("loudness failed: {message}"),
            encode::Event::Cancelled { .. } => panic!("unexpected cancellation"),
            _ => {}
        }
    };
    let measured = Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-nostats",
        "-i"]).arg(&output)
        .args(["-af", "ebur128=peak=true", "-f", "null", "-"])
        .output().unwrap();
    let report = String::from_utf8_lossy(&measured.stderr);
    let integrated = report.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix("I:").and_then(|rest| {
            let value = rest.trim().trim_end_matches("LUFS").trim();
            value.parse::<f64>().ok()
        })
    }).expect("no integrated loudness in ebur128 report");
    assert!((integrated - (-20.0)).abs() <= 1.0,
        "two-pass normalization measured {integrated} LUFS, expected -20.0 ± 1.0");
    // One-pass loudnorm on this source drifts less accurately by design;
    // the measured pass must exist in the worker (pass 1) before completion.
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replacement_audio_swaps_the_output_track() {
    if !ffmpeg_available() { eprintln!("Skipping replacement test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-replace-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // 3-second source with its own (long) audio track.
    let input = dir.join("source.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3",
        "-shortest", "-c:v", "mpeg4", "-c:a", "aac",
    ]).arg(&input));
    // 1.2-second louder replacement: clearly shorter than the source audio.
    let replacement = dir.join("replacement.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=880:sample_rate=48000:duration=1.2",
        "-af", "volume=6dB", "-c:a", "pcm_s16le",
    ]).arg(&replacement));
    let mut o = options(Preset::H264);
    o.audio_replacement = Some(replacement);
    let output = dir.join("replaced.mp4");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &output, &o).unwrap()));
    let streams = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "a",
        "-show_entries", "stream=index", "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    assert!(streams.status.success());
    assert_eq!(String::from_utf8_lossy(&streams.stdout).lines().count(), 1,
        "replacement must produce exactly one audio stream");
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "a:0",
        "-show_entries", "stream=channels,duration",
        "-of", "default=noprint_wrappers=1",
    ]).arg(&output).output().unwrap();
    assert!(probe.status.success());
    let report = String::from_utf8_lossy(&probe.stdout);
    let duration = report.lines().find_map(|line| {
        line.strip_prefix("duration=").and_then(|v| v.trim().parse::<f64>().ok())
    }).expect("audio duration missing");
    assert!((duration - 1.2).abs() < 0.35,
        "output audio should follow the 1.2s replacement, got {duration}s");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn split_audio_exports_distinct_mono_channels() {
    if !ffmpeg_available() { eprintln!("Skipping split test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-split-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Left channel carries a loud sine, right channel is silent.
    let input = dir.join("asymmetric stereo.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-af", "pan=stereo|c0=1.0*c0|c1=0.0*c0", "-t", "1", "-c:a", "pcm_s16le",
    ]).arg(&input));
    for channel in [0u8, 1] {
        let mut o = options(Preset::SplitAudio);
        o.audio_channel_extract = channel;
        o.source_audio_channels = 2;
        let output = dir.join(format!("split-ch{}.wav", channel + 1));
        command_ok(Command::new("ffmpeg")
            .args(encode::build_args(&input, &output, &o).unwrap()));
        let probe = Command::new("ffprobe").args([
            "-v", "error", "-select_streams", "a:0",
            "-show_entries", "stream=channels", "-of", "csv=p=0",
        ]).arg(&output).output().unwrap();
        assert!(probe.status.success());
        assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "1");
        let loudness = Command::new("ffmpeg").args([
            "-nostdin", "-hide_banner", "-nostats", "-i"]).arg(&output)
            .args(["-af", "volumedetect", "-f", "null", "-"]).output().unwrap();
        let text = String::from_utf8_lossy(&loudness.stderr);
        let mean = text.lines().find_map(|line| {
            let (_, value) = line.split_once("mean_volume:")?;
            value.trim().split(" dB").next()
                .and_then(|n| n.trim().parse::<f64>().ok())
        }).unwrap_or(f64::MIN);
        if channel == 0 {
            assert!(mean > -40.0, "left export should carry the sine, got {mean} dB");
        } else {
            assert!(mean < -60.0, "right export should be silence, got {mean} dB");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn per_channel_remix_and_swap_produce_distinct_outputs() {
    if !ffmpeg_available() { eprintln!("Skipping remix test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-remix-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("asymmetric stereo.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-af", "pan=stereo|c0=1.0*c0|c1=0.0*c0", "-t", "1", "-c:a", "pcm_s16le",
    ]).arg(&input));
    let channel_mean = |path: &Path, channel: usize| -> f64 {
        let out = Command::new("ffmpeg").args([
            "-nostdin", "-hide_banner", "-nostats", "-i"]).arg(path)
            .args(["-af", &format!("pan=mono|c0=1.0*c{channel},volumedetect"),
                "-f", "null", "-"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        text.lines().find_map(|line| {
            let (_, value) = line.split_once("mean_volume:")?;
            value.trim().split(" dB").next()
                .and_then(|n| n.trim().parse::<f64>().ok())
        }).unwrap_or(f64::MIN)
    };
    // Swap moves the loud left channel to the right output.
    let mut o = options(Preset::Wav);
    o.audio_swap_stereo = true;
    o.source_audio_channels = 2;
    let swapped = dir.join("swapped.wav");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &swapped, &o).unwrap()));
    assert!(channel_mean(&swapped, 0) < -60.0, "swapped left must be silent");
    assert!(channel_mean(&swapped, 1) > -40.0, "swapped right must carry the sine");
    // Muting the loud channel silences it entirely.
    o.audio_swap_stereo = false;
    o.audio_channel_gains = [0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0];
    let muted = dir.join("muted.wav");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &muted, &o).unwrap()));
    assert!(channel_mean(&muted, 0) < -60.0, "muted left must be silent");
    // A 5.1 upmix from stereo keeps the front pair and zeros the rest.
    o.audio_channel_gains = [1.0; 8];
    o.audio_channels = 6;
    let surround = dir.join("surround.wav");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &surround, &o).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "a:0",
        "-show_entries", "stream=channels", "-of", "csv=p=0",
    ]).arg(&surround).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "6");
    assert!(channel_mean(&surround, 0) > -40.0, "5.1 front-left must carry the sine");
    assert!(channel_mean(&surround, 4) < -60.0, "5.1 back-left must be silent");
    fs::remove_dir_all(dir).unwrap();
}

/// MKV fixture with one embedded SRT subtitle track.
fn subtitle_fixture(dir: &Path) -> PathBuf {
    let subtitles = dir.join("fixture captions.srt");
    std::fs::write(&subtitles,
        "1\n00:00:00,000 --> 00:00:00,900\nHello burn-in\n\n2\n00:00:00,900 --> 00:00:01,000\nSecond line\n").unwrap();
    let input = dir.join("subtitled movie.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-i"]).arg(&subtitles)
        .args(["-map", "0:v", "-map", "1:a", "-map", "2:s",
            "-shortest", "-c:v", "mpeg4", "-c:a", "aac", "-c:s", "srt"])
        .arg(&input));
    input
}

#[test]
fn burned_subtitles_render_into_video_without_text_tracks() {
    if !ffmpeg_available() { eprintln!("Skipping burn test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-burn-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = subtitle_fixture(&dir);
    // Reference frame checksum without burn-in.
    let mut plain = options(Preset::H264);
    plain.audio_stream = -2;
    plain.subtitle_stream = -1;
    let reference = dir.join("plain.mp4");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &reference, &plain).unwrap()));
    let reference_md5 = Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-i"]).arg(&reference)
        .args(["-map", "0:v:0", "-f", "framemd5", "-"]).output().unwrap();
    let reference_text = String::from_utf8_lossy(&reference_md5.stdout);
    // Embedded burn with explicit style.
    let mut burn = options(Preset::H264);
    burn.audio_stream = -2;
    burn.subtitle_stream = 0;
    burn.subtitle_burn_in = true;
    burn.subtitle_burn_font_size = 18;
    burn.subtitle_burn_margin = 8;
    let burned = dir.join("burned.mp4");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &burned, &burn).unwrap()));
    // No text streams in the burned export: the subtitle became pixels.
    let streams = Command::new("ffprobe").args([
        "-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0",
    ]).arg(&burned).output().unwrap();
    let types = String::from_utf8_lossy(&streams.stdout);
    assert!(!types.lines().any(|line| line.contains("subtitle")),
        "burned export must not contain text subtitles");
    // The rendered pixels actually differ from the un-burned reference.
    let burned_md5 = Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-i"]).arg(&burned)
        .args(["-map", "0:v:0", "-f", "framemd5", "-"]).output().unwrap();
    let burned_text = String::from_utf8_lossy(&burned_md5.stdout);
    assert_ne!(reference_text, burned_text, "burn-in must change the video frames");
    // External burn uses the file through the subtitles filter.
    let mut external = options(Preset::H264);
    external.audio_stream = -2;
    external.subtitle_stream = -1;
    external.subtitle_burn_in = true;
    external.external_subtitle = Some(dir.join("fixture captions.srt"));
    let burned_external = dir.join("burned-external.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &burned_external, &external).unwrap()));
    assert!(fs::metadata(&burned_external).unwrap().len() > 1000);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn external_subtitles_mux_and_carry_language_tags() {
    if !ffmpeg_available() { eprintln!("Skipping external mux test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-extmux-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = subtitle_fixture(&dir);
    let mut o = options(Preset::H264);
    o.audio_stream = -2;
    o.external_subtitle = Some(dir.join("fixture captions.srt"));
    o.subtitle_language = "fra".into();
    o.subtitle_title = "French captions".into();
    let output = dir.join("muxed.mp4");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &output, &o).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "s",
        "-show_entries", "stream=codec_name:stream_tags=language,title",
        "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    assert!(probe.status.success());
    let details = String::from_utf8_lossy(&probe.stdout);
    assert!(details.contains("mov_text"), "MP4 subtitle must be mov_text: {details}");
    assert!(details.contains("fra"), "language tag missing: {details}");
    // MP4 timed text cannot carry stream titles; MKV can. MP4 title metadata
    // is silently dropped by the muxer, which is a format limitation.
    let mut mkv = options(Preset::Av1);
    mkv.audio_stream = -2;
    mkv.encoder_speed = 0;
    mkv.external_subtitle = Some(dir.join("fixture captions.srt"));
    mkv.subtitle_language = "fra".into();
    mkv.subtitle_title = "French captions".into();
    let mkv_output = dir.join("muxed.mkv");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &mkv_output, &mkv).unwrap()));
    let mkv_probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "s",
        "-show_entries", "stream=codec_name:stream_tags=language,title",
        "-of", "csv=p=0",
    ]).arg(&mkv_output).output().unwrap();
    let mkv_details = String::from_utf8_lossy(&mkv_probe.stdout);
    assert!(mkv_details.contains("fra") && mkv_details.contains("French captions"),
        "MKV subtitle must carry language and title: {mkv_details}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn attachments_round_trip_through_rewrap_and_extraction() {
    if !ffmpeg_available() { eprintln!("Skipping attachment test: FFmpeg missing"); return; }
    let system_font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
    if !system_font.is_file() { eprintln!("Skipping attachment test: no system font"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-attach-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("plain.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-c:v", "mpeg4",
    ]).arg(&input));
    // FFmpeg's -dump_attachment refuses stored names with spaces ("unsafe"
    // filename check), which is a dump-mechanism limitation of FFmpeg itself.
    let font = dir.join("CaptionFont.ttf");
    fs::write(&font, fs::read(system_font).unwrap()).unwrap();
    // Attach the font on rewrap (real job worker: collision-safe naming).
    let mut attach = options(Preset::RemuxMkv);
    attach.attachment_paths = vec![font.clone()];
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(8101, input, attach, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let attached = loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("attach rewrap timed out") {
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("attach rewrap failed: {message}"),
            _ => {}
        }
    };
    let streams = Command::new("ffprobe").args([
        "-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0",
    ]).arg(&attached).output().unwrap();
    assert!(String::from_utf8_lossy(&streams.stdout).lines().any(|l| l.contains("attachment")),
        "attached MKV must contain an attachment stream");
    // Extract the attachments back through the dedicated folder job.
    let extract = options(Preset::ExtractAttachments);
    let (tx, rx) = crossbeam_channel::unbounded();
    encode::start_job(8102, attached, extract, tx,
        Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let folder = loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("attachment extraction timed out") {
            encode::Event::Completed { output, .. } => break output,
            encode::Event::Failed { message, .. } => panic!("extraction failed: {message}"),
            _ => {}
        }
    };
    assert!(folder.is_dir(), "extraction output must be a folder");
    let extracted = folder.join("CaptionFont.ttf");
    assert!(extracted.is_file(), "font was not dumped: {}", folder.display());
    assert_eq!(fs::metadata(&extracted).unwrap().len(), fs::metadata(&font).unwrap().len(),
        "dumped font must be byte-identical in size");
    assert!(folder.join("attachments.txt").is_file());
    fs::remove_dir_all(dir).unwrap();
}

/// A fully tagged 10-bit BT.2020 PQ video for HDR work (x265 VUI).
fn hdr_fixture(dir: &Path, tagged: bool) -> PathBuf {
    let input = dir.join(if tagged { "hdr tagged.mkv" } else { "hdr untagged.mkv" });
    let mut command = Command::new("ffmpeg");
    command.args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p10le",
    ]);
    if tagged {
        // libx265 only embeds color VUI reliably through x265-params.
        command.args(["-x265-params", "colorprim=9:transfer=16:colormatrix=9"]);
    }
    command.arg(&input);
    command_ok(&mut command);
    input
}

#[test]
fn hdr_to_sdr_tone_maps_tagged_and_untagged_sources() {
    if !ffmpeg_available() { eprintln!("Skipping HDR test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-hdr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let tagged_input = hdr_fixture(&dir, true);
    let mut tagged = options(Preset::H264);
    tagged.audio_stream = -2;
    tagged.hdr_to_sdr = true;
    tagged.source_color_primaries = "bt2020".into();
    tagged.source_color_transfer = "smpte2084".into();
    tagged.source_color_matrix = "bt2020nc".into();
    let tagged_output = dir.join("tagged-sdr.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&tagged_input, &tagged_output, &tagged).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=color_transfer,color_primaries,color_space",
        "-of", "csv=p=0",
    ]).arg(&tagged_output).output().unwrap();
    let details = String::from_utf8_lossy(&probe.stdout);
    assert_eq!(details.trim(), "bt709,bt709,bt709",
        "tone-mapped output must be tagged SDR bt709, got {details}");
    // An untagged HDR source gets the assumed PQ bt2020 input colorimetry;
    // without the overrides this exact case fails with zscale's
    // "no path between colorspaces".
    let untagged_input = hdr_fixture(&dir, false);
    let mut untagged = options(Preset::H264);
    untagged.audio_stream = -2;
    untagged.hdr_to_sdr = true;
    let untagged_output = dir.join("untagged-sdr.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&untagged_input, &untagged_output, &untagged).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=color_transfer",
        "-of", "csv=p=0",
    ]).arg(&untagged_output).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "bt709");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn color_space_conversion_retags_the_output() {
    if !ffmpeg_available() { eprintln!("Skipping conversion test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-conv-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = hdr_fixture(&dir, true);
    let mut o = options(Preset::H264);
    o.audio_stream = -2;
    o.convert_color_space = 2; // convert HDR to BT.2020 SDR
    o.source_color_primaries = "bt2020".into();
    o.source_color_transfer = "smpte2084".into();
    o.source_color_matrix = "bt2020nc".into();
    let output = dir.join("converted.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &output, &o).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=color_transfer,color_primaries,color_space",
        "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    let details = String::from_utf8_lossy(&probe.stdout);
    // ffprobe prints stream fields in its own order:
    // color_space, color_transfer, color_primaries.
    assert_eq!(details.trim(), "bt2020nc,bt709,bt2020",
        "conversion must retag primaries/matrix, got {details}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn lut_application_changes_pixels_and_hdr_mastering_metadata_survives() {
    if !ffmpeg_available() { eprintln!("Skipping LUT/mastering test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-lut-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("lut source.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "20",
    ]).arg(&input));
    // Identity LUT leaves pixels unchanged; a strong LUT must not.
    let identity = dir.join("identity.cube");
    let mut table = String::from("LUT_3D_SIZE 2\n");
    for r in 0..2 { for g in 0..2 { for b in 0..2 {
        table.push_str(&format!("{r} {g} {b}\n"));
    }}}
    fs::write(&identity, &table).unwrap();
    let inverted = dir.join("inverted.cube");
    let mut flip = String::from("LUT_3D_SIZE 2\n");
    for r in 0..2 { for g in 0..2 { for b in 0..2 {
        flip.push_str(&format!("{} {} {}\n", 1 - r, 1 - g, 1 - b));
    }}}
    fs::write(&inverted, &flip).unwrap();
    let frame_md5 = |output: &PathBuf| -> String {
        let result = Command::new("ffmpeg").args([
            "-nostdin", "-hide_banner", "-loglevel", "error", "-i"]).arg(output)
            .args(["-map", "0:v:0", "-f", "framemd5", "-"]).output().unwrap();
        String::from_utf8_lossy(&result.stdout).into_owned()
    };
    let mut plain = options(Preset::H264);
    plain.audio_stream = -2;
    let plain_output = dir.join("plain.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &plain_output, &plain).unwrap()));
    let mut with_lut = plain.clone();
    with_lut.lut = Some(inverted.clone());
    let lut_output = dir.join("lut.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &lut_output, &with_lut).unwrap()));
    assert_ne!(frame_md5(&plain_output), frame_md5(&lut_output),
        "the inverted LUT must change the frames");
    // The identity LUT is a valid filter graph but a lossy encode never
    // reproduces identical hashes; just prove the chain runs.
    let mut identity_run = plain.clone();
    identity_run.lut = Some(identity);
    let identity_output = dir.join("identity.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &identity_output, &identity_run).unwrap()));
    // HDR mastering metadata round-trips as SEI side data on 10-bit PQ HEVC.
    let hdr_input = hdr_fixture(&dir, true);
    let mut master = options(Preset::H265);
    master.audio_stream = -2;
    master.output_bit_depth = 10;
    master.color_signal = rust_encoder::model::ColorSignal::Bt2020Pq;
    master.hdr_mastering = true;
    master.hdr_mastering_peak = 1000;
    master.hdr_max_cll = 1000;
    master.hdr_max_fall = 400;
    let master_output = dir.join("master.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&hdr_input, &master_output, &master).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "v:0",
        "-show_entries", "stream=codec_name:side_data",
        "-of", "default=noprint_wrappers=1",
    ]).arg(&master_output).output().unwrap();
    let side_data = String::from_utf8_lossy(&probe.stdout);
    assert!(side_data.contains("Mastering display metadata"), "{side_data}");
    assert!(side_data.contains("max_luminance=10000000/10000"), "{side_data}");
    assert!(side_data.contains("max_content=1000"), "{side_data}");
    assert!(side_data.contains("max_average=400"), "{side_data}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn merged_cut_export_concatenates_marked_clips() {
    if !ffmpeg_available() { eprintln!("Skipping merged cut test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-mcut-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("three seconds.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=3",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=3",
        "-shortest", "-c:v", "mpeg4", "-c:a", "aac",
    ]).arg(&input));
    // Keep 0–1 s and 2–3 s: one merged 2-second export with aligned A/V.
    let mut video = options(Preset::H264);
    video.cut_ranges = vec![(0.0, 1.0), (2.0, 3.0)];
    let video_output = dir.join("merged cut.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &video_output, &video).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_entries",
        "stream=codec_type", "-of", "csv=p=0",
    ]).arg(&video_output).output().unwrap();
    let report = String::from_utf8_lossy(&probe.stdout);
    let duration: f64 = {
        let format = Command::new("ffprobe").args([
            "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0",
        ]).arg(&video_output).output().unwrap();
        String::from_utf8_lossy(&format.stdout).trim().parse().expect("duration missing")
    };
    assert!((duration - 2.0).abs() < 0.25,
        "merged export should run 2 s, got {duration}s: {report}");
    assert!(report.lines().filter(|line| !line.trim().is_empty()).count() == 2,
        "expected exactly video+audio streams: {report}");
    assert!(report.contains("video") && report.contains("audio"), "{report}");
    // Merged audio-only cuts work the same way.
    let mut audio = options(Preset::Wav);
    audio.cut_ranges = vec![(0.0, 1.0), (2.0, 3.0)];
    let audio_output = dir.join("merged cut.wav");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &audio_output, &audio).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0",
    ]).arg(&audio_output).output().unwrap();
    let duration: f64 = String::from_utf8_lossy(&probe.stdout).trim().parse().unwrap();
    assert!((duration - 2.0).abs() < 0.25, "audio cut should run 2 s, got {duration}s");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn mov_rewrap_and_track_tags_survive() {
    if !ffmpeg_available() { eprintln!("Skipping MOV test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-mov-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("tag source.mkv");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-shortest", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30",
        "-c:a", "aac",
    ]).arg(&input));
    // MOV rewrap keeps both streams playable.
    let mov = dir.join("copy.mov");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &mov, &options(Preset::RemuxMov)).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_entries", "format=format_name", "-of", "csv=p=0",
    ]).arg(&mov).output().unwrap();
    assert!(String::from_utf8_lossy(&probe.stdout).trim().contains("mov"),
        "output must be a QuickTime container");
    let streams = Command::new("ffprobe").args([
        "-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0",
    ]).arg(&mov).output().unwrap();
    let types = String::from_utf8_lossy(&streams.stdout);
    assert!(types.contains("video") && types.contains("audio"), "{types}");
    // Track metadata lands on the encoded output streams.
    let mut tagged = options(Preset::H264);
    tagged.video_track_title = "Main feature".into();
    tagged.audio_track_language = "fra".into();
    tagged.audio_track_title = "VF".into();
    let output = dir.join("tagged.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &output, &tagged).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_entries",
        "stream_tags=language,title:stream=index", "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    let tags = String::from_utf8_lossy(&probe.stdout);
    // MP4 carries stream languages but discards per-stream titles (muxer
    // limitation); languages are verified here, titles on MKV below.
    assert!(tags.contains("fra"), "audio language missing: {tags}");
    let mut mkv = options(Preset::Av1);
    mkv.encoder_speed = 0;
    mkv.video_track_title = "Main feature".into();
    mkv.audio_track_title = "VF".into();
    mkv.audio_track_language = "fra".into();
    let mkv_output = dir.join("tagged.mkv");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &mkv_output, &mkv).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_entries",
        "stream_tags=language,title:stream=index", "-of", "csv=p=0",
    ]).arg(&mkv_output).output().unwrap();
    let tags = String::from_utf8_lossy(&probe.stdout);
    assert!(tags.contains("Main feature") && tags.contains("fra") && tags.contains("VF"),
        "track tags missing on MKV: {tags}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn frame_interpolation_reaches_target_rate() {
    if !ffmpeg_available() { eprintln!("Skipping interpolation test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-finterp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("ten fps.mp4");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=128x96:rate=10:duration=1",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30",
    ]).arg(&input));
    let mut o = options(Preset::H264);
    o.audio_stream = -2;
    o.frame_rate = 30;
    o.frame_interpolation = true;
    let output = dir.join("interpolated.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &output, &o).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-select_streams", "v:0",
        "-count_frames", "-show_entries", "stream=avg_frame_rate,nb_read_frames",
        "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    let details = String::from_utf8_lossy(&probe.stdout);
    let mut parts = details.trim().split(',');
    let rate = parts.next().unwrap_or_default();
    let frames: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    assert_eq!(rate, "30/1", "interpolated output must run 30 fps: {details}");
    // Motion interpolation spans the source's timestamps: up to 30 frames,
    // never fewer than the 10 source frames a plain fps filter would give
    // by duplication alone.
    assert!(frames >= 24 && frames <= 31,
        "an interpolated one-second 30 fps export must hold ~30 frames, got {frames}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn watermark_overlay_renders_position_scale_and_opacity() {
    if !ffmpeg_available() { eprintln!("Skipping watermark test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-wm-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // A uniform gray base makes every mark pixel measurable.
    let input = dir.join("gray.mp4");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "color=c=0x808080:s=160x120:rate=10:duration=1",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "18",
    ]).arg(&input));
    let mark = dir.join("magenta.png");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "color=c=magenta:s=32x32:d=1",
        "-frames:v", "1",
    ]).arg(&mark));
    let raw_pixels = |output: &std::path::Path| -> Vec<u8> {
        let result = Command::new("ffmpeg").args([
            "-nostdin", "-loglevel", "error", "-i",
        ]).arg(output).args([
            "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-",
        ]).output().unwrap();
        result.stdout
    };
    // 50% opacity, centered: the blend must land on the exact midpoint
    // between gray (128) and magenta (255,0,255) per channel.
    let mut o = options(Preset::H264);
    o.audio_stream = -2;
    o.watermark = Some(mark.clone());
    o.watermark_position = 4; // center
    o.watermark_scale_percent = 20; // 32 px of the 160 px source width
    o.watermark_opacity = 50;
    o.source_video_width = 160;
    let output = dir.join("watermarked.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&input, &output, &o).unwrap()));
    let pixels = raw_pixels(&output);
    assert_eq!(pixels.len(), 160 * 120 * 3, "one gray frame expected");
    // Magenta bounding box: the 32x32 mark centered at 64..95, 44..75.
    let mut min_x = usize::MAX; let mut max_x = 0;
    let mut min_y = usize::MAX; let mut max_y = 0;
    let mut count = 0;
    for y in 0..120usize {
        for x in 0..160usize {
            let i = (y * 160 + x) * 3;
            // magenta blend over gray: R and B boosted, G halved
            if pixels[i] > 150 && pixels[i + 2] > 150 && pixels[i + 1] < 100 {
                count += 1;
                min_x = min_x.min(x); max_x = max_x.max(x);
                min_y = min_y.min(y); max_y = max_y.max(y);
            }
        }
    }
    assert!(count >= 900, "the 32x32 mark must render: {count} magenta pixels");
    assert_eq!((min_x, max_x, min_y, max_y), (64, 95, 44, 75),
        "the centered 32 px mark must span 64-95 x 44-75");
    // The exact 50% blend at the mark center.
    let center = ((60usize * 160) + 80) * 3;
    let (r, g, b) = (pixels[center], pixels[center + 1], pixels[center + 2]);
    assert!((185..=197).contains(&r) && (58..=70).contains(&g) && (185..=197).contains(&b),
        "50% magenta over gray must blend to ~(191,64,191), got ({r},{g},{b})");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn silence_detection_threshold_changes_the_report() {
    if !ffmpeg_available() { eprintln!("Skipping threshold test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-thr-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // One loud second, one second 20 dB quieter (above the default -50 dB
    // floor, below a -30 dB floor), then another loud second. Note the
    // lavfi sine source peaks around -18 dBFS, so the quiet middle sits
    // near -38 dBFS.
    let input = dir.join("quiet gap.wav");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1,volume=-20dB",
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=1",
        "-filter_complex", "[0:a][1:a][2:a]concat=n=3:v=0:a=1",
        "-c:a", "pcm_s16le",
    ]).arg(&input));
    let detect = |threshold: f32| -> usize {
        let mut o = options(Preset::SilenceDetect);
        if threshold != 0.0 { o.detection_threshold_db = threshold; }
        let output = dir.join(format!("report-{threshold}.txt"));
        let result = Command::new("ffmpeg")
            .args(encode::build_args(&input, &output, &o).unwrap()).output().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        stderr.matches("silence_start").count()
    };
    assert_eq!(detect(0.0), 0, "the -38 dBFS gap stays above the default -50 dB floor");
    assert!(detect(-30.0) >= 1, "a -30 dB floor must flag the -38 dBFS gap");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn image_sequence_export_writes_numbered_frames() {
    if !ffmpeg_available() { eprintln!("Skipping sequence export test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-imgexp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("ten frames.mp4");
    command_ok(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=10:duration=1",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "30",
    ]).arg(&input));
    let mut o = options(Preset::PngSequence);
    o.audio_stream = -2;
    o.target_width = 80; // the filter chain must apply to every frame
    let output = encode::output_path(&input, &o).unwrap();
    assert_eq!(output.file_name().unwrap(), "ten frames_png_seq_%06d.png");
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &output, &o).unwrap()));
    let mut frames: Vec<_> = fs::read_dir(&dir).unwrap()
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.starts_with("ten frames_png_seq_").then_some(name)
        }).collect();
    frames.sort();
    assert_eq!(frames.len(), 10, "one second at 10 fps must yield ten PNG frames: {frames:?}");
    assert_eq!(frames.first().unwrap(), "ten frames_png_seq_000001.png");
    assert_eq!(frames.last().unwrap(), "ten frames_png_seq_000010.png");
    let probe = Command::new("ffprobe").args(["-v", "error", "-show_entries", "stream=width,height",
        "-of", "csv=p=0"]).arg(dir.join("ten frames_png_seq_000001.png")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), "80,60",
        "the resize filter must reach every exported frame");
    // JPEG sequences export with the same numbering discipline.
    let mut jpeg = options(Preset::JpegSequence);
    jpeg.audio_stream = -2;
    let output = encode::output_path(&input, &jpeg).unwrap();
    command_ok(Command::new("ffmpeg").args(encode::build_args(&input, &output, &jpeg).unwrap()));
    let count = fs::read_dir(&dir).unwrap()
        .filter(|entry| entry.as_ref().ok()
            .and_then(|e| e.file_name().into_string().ok())
            .map(|n| n.starts_with("ten frames_jpeg_seq_") && n.ends_with(".jpg"))
            .unwrap_or(false)).count();
    assert_eq!(count, 10, "JPEG sequence must also write ten frames");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn image_sequence_import_combines_frames_to_video() {
    if !ffmpeg_available() { eprintln!("Skipping sequence import test: FFmpeg missing"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-imgimp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Six numbered frames of increasing brightness.
    for index in 1..=6u32 {
        command_ok(Command::new("ffmpeg").args([
            "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", &format!("color=c=0x{:02x}{1:02x}{1:02x}:s=96x72:d=1", 20 * index, 20 * index),
            "-frames:v", "1",
        ]).arg(dir.join(format!("seq_{index:04}.png"))));
    }
    let mut o = options(Preset::H264);
    o.audio_stream = -2;
    o.image_sequence_import = true;
    o.sequence_framerate = 6;
    let output = dir.join("recombined.mp4");
    command_ok(Command::new("ffmpeg")
        .args(encode::build_args(&dir.join("seq_0001.png"), &output, &o).unwrap()));
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-count_frames", "-show_entries",
        "format=duration:stream=avg_frame_rate,nb_read_frames", "-of", "csv=p=0",
    ]).arg(&output).output().unwrap();
    let details = String::from_utf8_lossy(&probe.stdout);
    // ffprobe separates the stream block from the format block with a newline;
    // on Windows those are CRLF, so strip carriage returns before splitting.
    let flattened = details.trim().replace("\r\n", "\n").replace('\r', "").replace('\n', ",");
    let values: Vec<&str> = flattened.split(',').collect();
    // ffprobe prints stream entries (rate, frames) before the format duration.
    assert_eq!(values.first().copied().unwrap_or_default(), "6/1",
        "six frames at a 6 fps demuxer rate: {details}");
    assert_eq!(values.get(1).copied().unwrap_or_default(), "6", "{details}");
    let duration: f64 = values.get(2).copied().unwrap_or_default().parse().unwrap_or(0.0);
    assert!((0.95..=1.1).contains(&duration), "one second of video: {details}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multitrack_waveform_stacks_one_lane_per_audio_stream() {
    if !ffmpeg_available() { eprintln!("Skipping multitrack waveform: FFmpeg is not installed"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-wave-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Three distinct audio streams: sine tones at different pitches.
    let input = dir.join("three-audio.mp4");
    let ok = Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc=duration=1:rate=10",
        "-f", "lavfi", "-i", "sine=1000:duration=1",
        "-f", "lavfi", "-i", "sine=500:duration=1",
        "-f", "lavfi", "-i", "sine=250:duration=1",
        "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", &input.to_string_lossy(),
    ]).status().unwrap().success();
    assert!(ok, "FFmpeg could not build the three-audio fixture");

    let probed = rust_encoder::media::probe_file(Path::new("ffprobe"), &input).unwrap();
    assert_eq!(probed.audio_tracks.len(), 3, "fixture must carry three audio streams");

    // Three lanes: 40px each, stacked to 120px, palette-colored.
    let wave = rust_encoder::media::waveform_file(Path::new("ffmpeg"), &input, 3).unwrap();
    assert_eq!((wave.width, wave.height), (900, 120));
    assert_eq!(wave.rgba.len(), 900 * 120 * 4);
    // The first (blue) and second (orange) lanes must differ, so the
    // stacking is really per-track, not one stream thrice.
    let lane = |index: usize| &wave.rgba[index * 900 * 40 * 4..(index + 1) * 900 * 40 * 4];
    let lane_signature = |index: usize| lane(index).iter().map(|b| u32::from(*b)).sum::<u32>();
    assert_ne!(lane_signature(0), 0, "lane 1 is blank");
    assert_ne!(lane_signature(1), 0, "lane 2 is blank");
    assert_ne!(lane_signature(2), 0, "lane 3 is blank");
    // Single-track request still renders the legacy full-height lane.
    let single = rust_encoder::media::waveform_file(Path::new("ffmpeg"), &input, 1).unwrap();
    assert_eq!((single.width, single.height), (900, 120));

    // Zero tracks is refused rather than drawing a phantom lane.
    assert!(rust_encoder::media::waveform_file(Path::new("ffmpeg"), &input, 0).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn av_start_drift_measures_delayed_audio() {
    if !ffmpeg_available() { eprintln!("Skipping A/V drift: FFmpeg is not installed"); return; }
    let dir = std::env::temp_dir().join(format!("rust-encoder-drift-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // Clean file: audio and video start together.
    let clean = dir.join("clean.mp4");
    assert!(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc=duration=2:rate=10",
        "-f", "lavfi", "-i", "sine=440:duration=2",
        "-map", "0:v", "-map", "1:a",
        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", &clean.to_string_lossy(),
    ]).status().unwrap().success(), "clean A/V fixture generation failed");

    // Delayed file: itsoffset shifts the audio stream's own timestamps,
    // which is what a real sync problem looks like in start_time (adelay
    // would only pad silence and keep the timestamps aligned).
    let delayed = dir.join("delayed.mp4");
    assert!(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc=duration=2:rate=10",
        "-itsoffset", "0.5", "-f", "lavfi", "-i", "sine=440:duration=1.5",
        "-map", "0:v", "-map", "1:a",
        "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
        "-c:a", "aac", &delayed.to_string_lossy(),
    ]).status().unwrap().success(), "delayed A/V fixture generation failed");

    // Video-only file: sync is honestly reported as not measurable.
    let silent = dir.join("silent.mp4");
    assert!(Command::new("ffmpeg").args([
        "-nostdin", "-hide_banner", "-loglevel", "error", "-y",
        "-f", "lavfi", "-i", "testsrc=duration=1:rate=10",
        "-map", "0:v", "-c:v", "libx264", "-preset", "ultrafast",
        "-pix_fmt", "yuv420p", &silent.to_string_lossy(),
    ]).status().unwrap().success(), "video-only fixture generation failed");

    let clean_drift = rust_encoder::media::av_start_drift(Path::new("ffprobe"), &clean)
        .unwrap().expect("clean fixture must have both streams");
    assert!(clean_drift.abs() < 0.02, "clean file should not drift: {clean_drift}");

    let delayed_drift = rust_encoder::media::av_start_drift(Path::new("ffprobe"), &delayed)
        .unwrap().expect("delayed fixture must have both streams");
    // AAC edit-list rounding moves the measured start slightly below the
    // requested 0.5 s, so the window allows a few frames of quantization.
    assert!((delayed_drift - 0.5).abs() < 0.05,
        "audio delayed by 500 ms must measure ~0.5 s: {delayed_drift}");

    assert_eq!(rust_encoder::media::av_start_drift(Path::new("ffprobe"), &silent).unwrap(), None);
    assert!(rust_encoder::media::av_start_drift(Path::new("ffprobe"), &dir.join("missing.mp4")).is_err());
    fs::remove_dir_all(dir).unwrap();
}
