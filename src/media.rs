use serde::Deserialize;
use std::{path::{Path, PathBuf}, process::Command};

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub duration_sec: Option<f64>,
    pub video_codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub video_frame_rate: Option<f64>,
    pub video_tracks: Vec<MediaTrack>,
    pub audio_tracks: Vec<MediaTrack>,
    pub subtitle_tracks: Vec<MediaTrack>,
}

#[derive(Clone, Debug, Default)]
pub struct MediaTrack {
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub channels: Option<u32>,
    // Video-stream color tags reported by FFprobe (e.g. bt2020/smpte2084).
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_matrix: Option<String>,
    pub width: Option<u32>,
}

impl MediaTrack {
    pub fn description(&self, index: usize) -> String {
        let mut s = format!("#{} {}", index, self.codec);
        if let Some(lang) = &self.language { s.push_str(&format!(" [{lang}]")); }
        if let Some(ch) = self.channels { s.push_str(&format!(" {ch}ch")); }
        if let Some(title) = &self.title { s.push_str(&format!(" — {title}")); }
        s
    }
}

impl MediaInfo {
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let (Some(w), Some(h)) = (self.width, self.height) {
            parts.push(format!("{w}×{h}"));
        }
        if let Some(codec) = &self.video_codec { parts.push(codec.to_uppercase()); }
        if let Some(codec) = &self.audio_codec { parts.push(codec.to_uppercase()); }
        if let Some(duration) = self.duration_sec { parts.push(format!("{duration:.1}s")); }
        parts.join(" · ")
    }
}

#[derive(Deserialize)]
struct ProbeOutput { format: Option<ProbeFormat>, #[serde(default)] streams: Vec<ProbeStream> }
#[derive(Deserialize)]
struct ProbeFormat { duration: Option<String> }
#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>, codec_name: Option<String>,
    width: Option<u32>, height: Option<u32>, channels: Option<u32>, duration: Option<String>,
    avg_frame_rate: Option<String>,
    color_primaries: Option<String>, color_transfer: Option<String>,
    color_space: Option<String>,
    tags: Option<ProbeTags>,
}

#[derive(Deserialize)]
struct ProbeTags { language: Option<String>, title: Option<String> }

/// Parse the rational frame rate reported by ffprobe (e.g. 30000/1001).
fn parse_frame_rate(value: &str) -> Option<f64> {
    let rate = if let Some((num, den)) = value.split_once('/') {
        let numerator = num.parse::<f64>().ok()?;
        let denominator = den.parse::<f64>().ok()?;
        numerator / denominator
    } else {
        value.parse::<f64>().ok()?
    };
    (rate.is_finite() && (1.0..=240.0).contains(&rate)).then_some(rate)
}

pub fn probe_file(binary: &Path, path: &Path) -> Result<MediaInfo, String> {
    if !path.is_file() { return Err("Input file does not exist".into()); }
    let output = Command::new(binary)
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path).output().map_err(|e| format!("Could not start {}: {e}", binary.display()))?;
    if !output.status.success() {
        return Err(format!("ffprobe: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    parse_probe(&output.stdout)
}

fn parse_probe(data: &[u8]) -> Result<MediaInfo, String> {
    let parsed: ProbeOutput = serde_json::from_slice(data).map_err(|e| format!("Invalid ffprobe output: {e}"))?;
    let mut info = MediaInfo { duration_sec: parsed.format.and_then(|f| f.duration).and_then(|s| s.parse::<f64>().ok()), ..Default::default() };
    for stream in parsed.streams {
        let track = MediaTrack {
            codec: stream.codec_name.clone().unwrap_or_else(|| "unknown".into()),
            language: stream.tags.as_ref().and_then(|t| t.language.clone()),
            title: stream.tags.as_ref().and_then(|t| t.title.clone()),
            channels: stream.channels,
            color_primaries: stream.color_primaries.clone(),
            color_transfer: stream.color_transfer.clone(),
            color_matrix: stream.color_space.clone(),
            width: stream.width,
        };
        match stream.codec_type.as_deref() {
            Some("video") => info.video_tracks.push(track),
            Some("audio") => info.audio_tracks.push(track),
            Some("subtitle") => info.subtitle_tracks.push(track),
            _ => {}
        }
        match stream.codec_type.as_deref() {
            Some("video") if info.video_codec.is_none() => {
                info.video_codec = stream.codec_name;
                info.width = stream.width; info.height = stream.height;
                info.video_frame_rate = stream.avg_frame_rate.as_deref().and_then(parse_frame_rate);
                if info.duration_sec.is_none() {
                    info.duration_sec = stream.duration.and_then(|s| s.parse::<f64>().ok());
                }
            }
            Some("audio") if info.audio_codec.is_none() => {
                info.audio_codec = stream.codec_name;
                info.audio_channels = stream.channels;
            }
            _ => {}
        }
    }
    info.duration_sec = info.duration_sec.filter(|v| v.is_finite() && *v > 0.0);
    Ok(info)
}

pub fn probe_async(id: u64, tool: PathBuf, path: PathBuf, sender: crossbeam_channel::Sender<crate::encode::Event>) {
    std::thread::spawn(move || {
        let result = probe_file(&tool, &path);
        let _ = sender.send(crate::encode::Event::Probed { id, result });
    });
}

/// A decoded RGBA thumbnail, sent from a worker without touching the GUI thread.
#[derive(Debug)]
pub struct Thumbnail {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub fn thumbnail_file(ffmpeg: &Path, path: &Path) -> Result<Thumbnail, String> {
    thumbnail_file_at(ffmpeg, path, 0.0)
}

pub fn thumbnail_file_at(ffmpeg: &Path, path: &Path, seek_seconds: f64) -> Result<Thumbnail, String> {
    if !seek_seconds.is_finite() || seek_seconds < 0.0 { return Err("Invalid thumbnail seek position".into()); }
    if !path.is_file() { return Err("Input file not found".into()); }
    let output = Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-ss"])
        .arg(format!("{seek_seconds:.3}"))
        .arg("-i").arg(path)
        // BMP instead of PNG: the image2pipe BMP encoder ships in every FFmpeg
        // build (the auto-downloaded minimal builds lack PNG), and it is
        // lossless, so preview frames stay pixel-exact.
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=640:-2", "-f", "image2pipe", "-vcodec", "bmp", "pipe:1"])
        .output()
        .map_err(|e| format!("Could not start preview generator: {e}"))?;
    if !output.status.success() {
        return Err(format!("Preview unavailable: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let img = image::load_from_memory_with_format(&output.stdout, image::ImageFormat::Bmp)
        .map_err(|e| format!("Could not decode preview: {e}"))?.to_rgba8();
    let (width, height) = img.dimensions();
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err("Preview image dimensions are invalid".into());
    }
    Ok(Thumbnail { width: width as usize, height: height as usize, rgba: img.into_raw() })
}

/// Lane colors that stay distinguishable on the dark and light themes.
pub const WAVEFORM_PALETTE: &[&str] = &[
    "0x54b5e5", "0xe59b3b", "0x54b577", "0x9b54e5",
    "0xe55454", "0x54e5c8", "0xe5d054", "0xe554a1",
];
const WAVEFORM_MAX_LANES: usize = 8;
const WAVEFORM_WIDTH: u32 = 900;
const WAVEFORM_TOTAL_HEIGHT: u32 = 120;

/// Render one waveform lane per audio stream, stacked into one bounded
/// 900px-wide BMP in the FFmpeg worker, never on the UI thread. Each lane
/// uses its own palette color so tracks stay readable side by side; more
/// than eight tracks are truncated to the first eight.
pub fn waveform_file(ffmpeg: &Path, path: &Path, tracks: usize) -> Result<Thumbnail, String> {
    if !path.is_file() { return Err("Input file not found".into()); }
    if tracks == 0 { return Err("No audio streams to draw".into()); }
    let lanes = tracks.min(WAVEFORM_MAX_LANES);
    let lane_height = (WAVEFORM_TOTAL_HEIGHT / lanes as u32).max(10);
    let mut filter = String::new();
    for lane in 0..lanes {
        filter.push_str(&format!(
            "[0:a:{lane}]showwavespic=s={WAVEFORM_WIDTH}x{lane_height}:colors={}[w{lane}];",
            WAVEFORM_PALETTE[lane % WAVEFORM_PALETTE.len()]));
    }
    if lanes == 1 {
        // vstack needs at least two inputs and no labels; a single lane
        // goes straight through like the original all-audio render.
        filter = format!("[0:a:0]showwavespic=s={WAVEFORM_WIDTH}x{lane_height}:colors={}",
            WAVEFORM_PALETTE[0]);
    } else {
        for lane in 0..lanes { filter.push_str(&format!("[w{lane}]")); }
        filter.push_str(&format!("vstack=inputs={lanes}"));
    }
    let output = Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-filter_complex", &filter,
            "-frames:v", "1", "-f", "image2pipe", "-vcodec", "bmp", "pipe:1"])
        .output()
        .map_err(|e| format!("Could not start waveform generator: {e}"))?;
    if !output.status.success() {
        return Err(format!("Waveform unavailable: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let img = image::load_from_memory_with_format(&output.stdout, image::ImageFormat::Bmp)
        .map_err(|e| format!("Cannot decode waveform: {e}"))?.to_rgba8();
    let (width, height) = img.dimensions();
    let expected_height = lane_height * lanes as u32;
    if width != WAVEFORM_WIDTH || height != expected_height {
        return Err(format!("Unexpected waveform dimensions {width}x{height}"));
    }
    Ok(Thumbnail { width: width as usize, height: height as usize, rgba: img.into_raw() })
}

pub fn waveform_async(id: u64, ffmpeg: PathBuf, path: PathBuf, tracks: usize,
    sender: crossbeam_channel::Sender<crate::encode::Event>) {
    std::thread::spawn(move || {
        let result = waveform_file(&ffmpeg, &path, tracks);
        let _ = sender.send(crate::encode::Event::WaveformReady { id, result });
    });
}

/// Measure the A/V start drift: how far the first audio packet leads or
/// lags the first video frame, in seconds. `Ok(None)` means the file has
/// no audio or no video stream, so sync is not measurable.
pub fn av_start_drift(ffprobe: &Path, path: &Path) -> Result<Option<f64>, String> {
    if !path.is_file() { return Err("Input file not found".into()); }
    let output = Command::new(ffprobe)
        .args(["-v", "error", "-show_entries",
            "stream=index,codec_type,start_time", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("Could not start FFprobe: {e}"))?;
    if !output.status.success() {
        return Err(format!("Sync check unavailable: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let parsed: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Cannot parse sync check output: {e}"))?;
    let mut video_start: Option<f64> = None;
    let mut audio_start: Option<f64> = None;
    let Some(streams) = parsed["streams"].as_array() else {
        return Err("Sync check returned no streams".into());
    };
    for stream in streams {
        let start = stream["start_time"].as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .unwrap_or(0.0);
        match stream["codec_type"].as_str() {
            Some("video") if video_start.is_none() => video_start = Some(start),
            Some("audio") if audio_start.is_none() => audio_start = Some(start),
            _ => {}
        }
    }
    Ok(match (video_start, audio_start) {
        (Some(video), Some(audio)) => Some(audio - video),
        _ => None,
    })
}

pub fn drift_async(id: u64, ffprobe: PathBuf, path: PathBuf,
    sender: crossbeam_channel::Sender<crate::encode::Event>) {
    std::thread::spawn(move || {
        let result = av_start_drift(&ffprobe, &path);
        let _ = sender.send(crate::encode::Event::DriftReady { id, result });
    });
}

pub fn thumbnail_async(id: u64, seek_ms: u64, ffmpeg: PathBuf, path: PathBuf, sender: crossbeam_channel::Sender<crate::encode::Event>) {
    std::thread::spawn(move || {
        let result = thumbnail_file_at(&ffmpeg, &path, seek_ms as f64 / 1000.0);
        let _ = sender.send(crate::encode::Event::PreviewReady { id, seek_ms, result });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_typical_ffprobe_json() {
        let json = br#"{"format":{"duration":"12.5"},"streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080},{"codec_type":"audio","codec_name":"aac","channels":2}]}"#;
        let info = parse_probe(json).unwrap();
        assert_eq!(info.duration_sec, Some(12.5));
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.video_tracks.len(), 1);
        assert_eq!(info.audio_tracks.len(), 1);
    }
    #[test]
    fn frame_rate_parser_guards_zero_and_invalid_rates() {
        assert_eq!(parse_frame_rate("30000/1001").unwrap().round(), 30.0);
        assert_eq!(parse_frame_rate("25"), Some(25.0));
        for rate in ["0/0", "1/0", "400/1", "NaN", "", "0"] {
            assert_eq!(parse_frame_rate(rate), None);
        }
    }
    #[test]
    fn missing_duration_is_valid() {
        let info = parse_probe(br#"{"streams":[]}"#).unwrap();
        assert!(info.duration_sec.is_none());
    }
}
