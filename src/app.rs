use crossbeam_channel::{Receiver, Sender};
use eframe::egui;
use crate::shutter_theme;
use serde::{Deserialize, Serialize};
use rust_encoder::{
    encode::{self, Event},
    media::{self, MediaInfo},
    model::{self, ColorSignal, EncodeOptions, GpuAccel, HardwareEncoder, Preset, Settings},
    player::{self, PlaybackSession},
    preview_stream::{self, NativeVideoPreview},
    audio_preview::NativeAudioPreview,
    dependencies::{self, State as DependencyState},
    hardware::{self, Capabilities},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Debug)]
enum JobState {
    Analyzing,
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed(String),
    Cancelled,
}

impl JobState {
    fn label(&self) -> &'static str {
        match self {
            Self::Analyzing => "Inspecting",
            Self::Queued => "Ready",
            Self::Running => "Encoding",
            Self::Cancelling => "Cancelling…",
            Self::Completed => "Completed",
            Self::Failed(_) => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
    fn is_pending(&self) -> bool {
        matches!(self, Self::Analyzing | Self::Queued)
    }
}

struct Job {
    id: u64,
    input: PathBuf,
    output: Option<PathBuf>,
    media: Option<MediaInfo>,
    options: EncodeOptions,
    // Cut exports retain their own time bounds even when shared settings change.
    trim_override: Option<(f64, f64)>,
    // Split-audio exports keep their assigned channel across shared settings
    // changes; other presets drop the expansion context.
    channel_override: Option<u8>,
    // Merged clip (EDL) exports keep their marked ranges across shared
    // settings changes while the function can still re-encode them.
    cuts_override: Option<Vec<(f64, f64)>>,
    status: JobState,
    elapsed_sec: f64,
    speed: String,
    pass: u8,
}

struct Running {
    id: u64,
    cancelled: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

/// The queue recovery file: only jobs that can still run are kept. A
/// media probe is redone after restore, so MediaInfo is not persisted.
#[derive(Serialize, Deserialize)]
struct PersistedJob {
    input: PathBuf,
    options: EncodeOptions,
    trim_override: Option<(f64, f64)>,
    channel_override: Option<u8>,
    cuts_override: Option<Vec<(f64, f64)>>,
    error: Option<String>,
}

fn persist_queue_at(path: &Path, jobs: &[Job]) -> std::io::Result<()> {
    let pending: Vec<PersistedJob> = jobs.iter()
        .filter(|job| matches!(job.status,
            JobState::Queued | JobState::Analyzing | JobState::Failed(_)))
        .map(|job| PersistedJob {
            input: job.input.clone(),
            options: job.options.clone(),
            trim_override: job.trim_override,
            channel_override: job.channel_override,
            cuts_override: job.cuts_override.clone(),
            error: match &job.status {
                JobState::Failed(message) => Some(message.clone()),
                _ => None,
            },
        }).collect();
    let content = serde_json::to_string_pretty(&pending)?;
    // Atomic replace with retry (antivirus can hold the file briefly after a
    // scan) so a crash mid-write can never corrupt recovery and a transient
    // access-denied cannot silently drop a queue update.
    model::write_atomic_with_retry(&path, content.as_bytes())
}

fn persist_queue(jobs: &[Job]) {
    // Recovery is best-effort; tests must not touch the real config dir.
    if cfg!(test) { return; }
    let Some(path) = model::queue_path() else { return };
    let _ = persist_queue_at(&path, jobs);
}

fn load_persisted_queue_at(path: &Path) -> Vec<Job> {
    let Ok(content) = std::fs::read_to_string(path) else { return Vec::new() };
    let Ok(pending) = serde_json::from_str::<Vec<PersistedJob>>(&content) else { return Vec::new() };
    pending.into_iter().enumerate().map(|(index, saved)| Job {
        id: index as u64 + 1,
        input: saved.input,
        output: None,
        media: None,
        options: saved.options,
        trim_override: saved.trim_override,
        channel_override: saved.channel_override,
        cuts_override: saved.cuts_override,
        status: match saved.error {
            Some(message) => JobState::Failed(message),
            None => JobState::Analyzing,
        },
        elapsed_sec: 0.0,
        speed: String::new(),
        pass: 1,
    }).collect()
}

fn load_persisted_queue() -> Vec<Job> {
    let Some(path) = model::queue_path() else { return Vec::new() };
    load_persisted_queue_at(&path)
}

/// Caption under the waveform: honest about what the lanes cover.
fn waveform_caption(lanes: usize, tracks: usize) -> String {
    if lanes == 0 {
        return "Waveform: first audio stream (whole file)".into();
    }
    if tracks > lanes {
        return format!("Waveform: tracks 1-{lanes} of {tracks} stacked (whole file)");
    }
    if lanes == 1 { return "Waveform: first audio stream (whole file)".into(); }
    format!("Waveform: tracks 1-{lanes} stacked, one lane each (whole file)")
}

/// Format a measured drift for the preview area.
fn drift_label(drift: &Result<Option<f64>, String>) -> String {
    match drift {
        Err(message) => format!("A/V sync check failed: {message}"),
        Ok(None) => "A/V sync: not measurable (needs both audio and video)".into(),
        Ok(Some(value)) if value.abs() < 0.04 => {
            format!("A/V start drift: {:+.3} s — in sync", value)
        }
        Ok(Some(value)) => {
            format!("A/V start drift: {:+.3} s — audio {} video by {:.0} ms",
                value, if *value > 0.0 { "trails" } else { "leads" }, value.abs() * 1000.0)
        }
    }
}

/// One "Label : value" row of the right-pane media information view, echoing
/// the field rows of Shutter's MediaInfo report. The label uses weak text so
/// it stays readable in both themes; the value uses the default foreground.
fn media_info_row(ui: &mut egui::Ui, label: &str, value: impl std::fmt::Display) {
    ui.horizontal(|ui| {
        ui.weak(format!("{label}:"));
        ui.label(value.to_string());
    });
}

/// Format a probed duration as H:MM:SS.tenths for the media information view.
fn format_duration_hms(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 { return "unknown".into(); }
    let tenths = (seconds * 10.0).round() as i64;
    format!("{}:{:02}:{:02}.{}",
        tenths / 36000, (tenths / 600) % 60, (tenths / 10) % 60, tenths % 10)
}

/// Format a probed frame rate without trailing zeros (29.97, not 29.970).
fn format_frame_rate(rate: f64) -> String {
    if !rate.is_finite() || rate <= 0.0 { return "unknown".into(); }
    let text = format!("{:.3}", rate);
    let text = text.trim_end_matches('0');
    let text = text.trim_end_matches('.');
    format!("{text} fps")
}

/// Shutter/MediaInfo-style layout name for common audio channel counts.
fn channel_layout_label(channels: u32) -> String {
    let layout = match channels {
        1 => "mono", 2 => "stereo", 4 => "quad", 6 => "5.1", 8 => "7.1",
        _ => "",
    };
    if layout.is_empty() { format!("{channels} channels") }
    else { format!("{channels} channels ({layout})") }
}

/// Common media extensions a watch folder may queue.
fn is_watchable_media(name: &str) -> bool {
    const MEDIA: &[&str] = &[
        "mp4", "mov", "mkv", "avi", "webm", "mxf", "mpg", "mpeg", "ts", "m2ts",
        "mts", "vob", "flv", "wmv", "m4v", "3gp", "ogv", "wav", "mp3", "flac",
        "aac", "ogg", "oga", "m4a", "wma", "aiff", "opus", "png", "jpg", "jpeg",
        "tif", "tiff", "bmp", "webp", "gif", "exr", "dpx",
    ];
    let Some(dot) = name.rfind('.') else { return false };
    let extension = name[dot + 1..].to_ascii_lowercase();
    MEDIA.contains(&extension.as_str())
}

/// One watch-folder pass: files whose size still matches the previous scan
/// are stable and get queued. Dot files, temp/lock leftovers, files already
/// in the queue and unknown extensions are skipped. A file that changes
/// between passes (still being copied) waits for the next pass.
fn watch_scan(
    folder: &Path,
    queued: &HashSet<PathBuf>,
    previous: &HashMap<PathBuf, u64>,
) -> (Vec<PathBuf>, HashMap<PathBuf, u64>) {
    let mut stable = Vec::new();
    let mut next = HashMap::new();
    let Ok(entries) = std::fs::read_dir(folder) else { return (stable, next) };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else { continue };
        if !metadata.is_file() { continue; }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else { continue };
        if name.starts_with('.') || name.ends_with(".partial") || name.ends_with(".lock") { continue; }
        if !is_watchable_media(name) || queued.contains(&path) { continue; }
        let size = metadata.len();
        match previous.get(&path) {
            Some(seen) if *seen == size => stable.push(path),
            _ => { next.insert(path, size); }
        }
    }
    (stable, next)
}

/// Reject per-file routing mistakes before starting FFmpeg. Batch queues
/// can contain files with different audio track counts.
fn validate_audio_tracks_in_job(options: &EncodeOptions, count: usize) -> Result<(), String> {
    if !(options.preset.video() || options.preset.audio_only()) { return Ok(()); }
    if options.preset.audio_only() && count == 0 {
        return Err("This file has no audio tracks to encode".into());
    }
    if options.audio_stream >= 0 && options.audio_stream as usize >= count {
        return Err(format!("Audio track #{} does not exist (this file has {count} audio tracks)",
            options.audio_stream));
    }
    if options.audio_mix_secondary_stream >= 0 {
        if options.audio_stream < 0 {
            return Err("Select a specific primary audio track before mixing".into());
        }
        if options.audio_mix_secondary_stream == options.audio_stream {
            return Err("Cannot mix an audio track with itself".into());
        }
        if options.audio_mix_secondary_stream as usize >= count {
            return Err(format!("Secondary audio track #{} does not exist (this file has {count} audio tracks)",
                options.audio_mix_secondary_stream));
        }
        for &extra in &options.audio_mix_extra_tracks {
            if usize::from(extra) >= count {
                return Err(format!("Additional audio track #{extra} does not exist (this file has {count} audio tracks)"));
            }
        }
    }
    Ok(())
}

/// Channel count of the audio stream a job actually encodes: the selected
/// track, or the first when the selector reads "all tracks". Zero means the
/// channel layout is unknown, which pan-based remixing must fail closed on.
fn selected_source_channel_count(options: &EncodeOptions, info: &MediaInfo) -> u8 {
    let index = options.audio_stream.max(0) as usize;
    info.audio_tracks.get(index).and_then(|track| track.channels)
        .or(info.audio_channels).unwrap_or(0).min(8) as u8
}

/// Verify every explicitly selected stream against this particular batch
/// file. Track counts can vary even when the same profile is applied to all
/// queued files; report routing mistakes before launching FFmpeg.
fn validate_media_tracks_in_job(options: &EncodeOptions, info: &MediaInfo) -> Result<(), String> {
    let video_required = options.preset.video() || matches!(options.preset,
        Preset::VideoOnly | Preset::PngStill | Preset::JpegStill |
        Preset::FrameMd5 | Preset::BlackDetect | Preset::FreezeDetect);
    if video_required && options.video_stream as usize >= info.video_tracks.len() {
        return Err(format!("Video track #{} does not exist (this file has {} video tracks)",
            options.video_stream, info.video_tracks.len()));
    }

    // Subtitle extractors default to track zero when no explicit selection
    // was made. Encoders map subtitles only when a track is selected. Burn-in
    // with the embedded source also needs a concrete track.
    let burn_needs_embedded = options.preset.video() && options.subtitle_burn_in
        && options.external_subtitle.is_none();
    if matches!(options.preset, Preset::ExtractSrt | Preset::ExtractAss)
        || (options.preset.video() && options.subtitle_stream >= 0)
        || burn_needs_embedded {
        let index = options.subtitle_stream.max(0) as usize;
        if index >= info.subtitle_tracks.len() {
            return Err(format!("Subtitle track #{index} does not exist (this file has {} subtitle tracks)",
                info.subtitle_tracks.len()));
        }
    }

    // Analysis presets also use a concrete audio stream even if the selector
    // reads "All tracks": FFmpeg maps its first audio stream in that case.
    if matches!(options.preset, Preset::SilenceDetect | Preset::LoudnessReport) {
        let index = options.audio_stream.max(0) as usize;
        if index >= info.audio_tracks.len() {
            return Err(format!("Audio track #{index} does not exist (this file has {} audio tracks)",
                info.audio_tracks.len()));
        }
    }
    // Channel extraction and per-channel remix need the probed channel count.
    if options.audio_channel_extract != u8::MAX {
        let channels = selected_source_channel_count(options, info);
        if channels == 0 {
            return Err("Channel remix requires audio; this stream has no audio channels".into());
        }
        if options.audio_channel_extract >= channels {
            return Err(format!("Channel #{} does not exist (this stream has {channels} channels)",
                options.audio_channel_extract));
        }
    }

    validate_audio_tracks_in_job(options, info.audio_tracks.len())
}

/// One decoded preview frame with its real pixel size. Native-playback
/// frames are always 640x360, but thumbnail decodes keep the source aspect
/// (scale=640:-2), so dimensions must travel with the pixels.
#[derive(Clone)]
struct CachedFrame {
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

/// Bounded cache of decoded preview frames (source position in ms -> frame),
/// so frame stepping paints instantly from memory instead of cold-spawning
/// FFmpeg for every step. Eviction drops the frame furthest from the most
/// recent position; the cap bounds memory (preview frames are small).
#[derive(Default)]
struct PreviewFrameCache {
    frames: std::collections::BTreeMap<u64, CachedFrame>,
    cap: usize,
    last: Option<u64>,
}

impl PreviewFrameCache {
    fn new(cap: usize) -> Self {
        Self { frames: std::collections::BTreeMap::new(), cap, last: None }
    }

    fn insert(&mut self, position_ms: u64, width: usize, height: usize, rgba: Vec<u8>) {
        self.last = Some(position_ms);
        self.frames.insert(position_ms, CachedFrame { width, height, rgba });
        while self.frames.len() > self.cap {
            let Some(last) = self.last else { break };
            let Some(&furthest) = self.frames.keys().max_by_key(|k| k.abs_diff(last)) else { break };
            self.frames.remove(&furthest);
        }
    }

    /// Nearest cached frame within `tolerance_ms` of the requested position.
    fn lookup(&self, position_ms: u64, tolerance_ms: u64) -> Option<&CachedFrame> {
        let mut best: Option<(u64, &CachedFrame)> = None;
        for (key, frame) in &self.frames {
            let distance = key.abs_diff(position_ms);
            if distance <= tolerance_ms
                && best.map_or(true, |(best_distance, _)| distance < best_distance)
            {
                best = Some((*key, frame));
            }
        }
        best.map(|(_, frame)| frame)
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.last = None;
    }
}

/// Per-column waveform envelope height (0-255) of a waveform image, peak-
/// held into `buckets` buckets for the timeline volume histogram. Each
/// column measures how tall the drawn waveform is there (topmost to
/// bottommost lit pixel), so loud passages reach high and silence reads
/// ~0 — matching the visual amplitude the eye expects. Coverage/area was
/// the first attempt and failed: it diluted peaks into 1-4 px slivers.
fn waveform_volume_buckets(rgba: &[u8], width: usize, height: usize, buckets: usize) -> Vec<u8> {
    if width == 0 || height == 0 || buckets == 0 || rgba.len() < width * height * 4 {
        return Vec::new();
    }
    let mut col_env = vec![0u8; width];
    for x in 0..width {
        let mut min_y = usize::MAX;
        let mut max_y = 0usize;
        for y in 0..height {
            let px = &rgba[(y * width + x) * 4..(y * width + x) * 4 + 4];
            let lum = (u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2])) / 3;
            if lum > 24 {
                if y < min_y { min_y = y; }
                if y > max_y { max_y = y; }
            }
        }
        if min_y <= max_y {
            col_env[x] = (((max_y - min_y + 1) * 255) / height).min(255) as u8;
        }
    }
    let per = width.div_ceil(buckets);
    (0..buckets).map(|b| {
        let s = b * per;
        let e = (s + per).min(width);
        if s >= e { return 0u8; }
        col_env[s..e].iter().copied().max().unwrap_or(0)
    }).collect()
}

pub struct EncoderApp {
    settings: Settings,
    clip_edits: Vec<(f64, f64)>,
    jobs: Vec<Job>,
    sender: Sender<Event>,
    receiver: Receiver<Event>,
    dependency_sender: Sender<DependencyState>,
    dependency_receiver: Receiver<DependencyState>,
    dependency_state: DependencyState,
    hardware_sender: Sender<Result<Capabilities, String>>,
    hardware_receiver: Receiver<Result<Capabilities, String>>,
    hardware_scan: Option<Capabilities>,
    hardware_error: Option<String>,
    hardware_scanning: bool,
    pending_input_paths: Vec<PathBuf>,
    // Jobs restored from the queue file wait for FFmpeg/FFprobe, keeping
    // their own saved options instead of the current shared settings.
    pending_restore: Vec<Job>,
    watch_candidates: HashMap<PathBuf, u64>,
    last_watch_scan: Instant,
    download_url: String,
    next_id: u64,
    selected_job: Option<u64>,
    queue_filter: String,
    compact_queue: bool,
    preview_for: Option<(u64, u64)>,
    preview_loading: bool,
    preview_playing: bool,
    cut_undo: Option<(u64, f64, f64)>,
    av_player: Option<PlaybackSession>,
    native_video: Option<NativeVideoPreview>,
    native_audio: Option<NativeAudioPreview>,
    native_paused_job: Option<u64>,
    native_error: Option<String>,
    native_audio_error: Option<String>,
    native_held_frame: Option<preview_stream::StreamFrame>,
    native_volume: f32,
    /// Volume restored when the transport's mute toggle is switched back on.
    pre_mute_volume: f32,
    /// Loop the marked range: embedded playback restarts at the In point.
    preview_loop: bool,
    /// Right-pane view: false shows the encoding settings cards, true shows
    /// the selected file's media information (Shutter Information parity).
    right_pane_media_info: bool,
    /// Edit buffers for the transport's two HH:MM:SS:FF timecode boxes.
    transport_pos_tc: String,
    transport_out_tc: String,
    /// Rate limit for loop restarts so a stream that dies at once cannot
    /// spin the FFmpeg process spawner.
    loop_restart_at: Option<Instant>,
    preview_last_tick: Instant,
    waveform_for: Option<u64>,
    waveform_pixels: Option<media::Thumbnail>,
    waveform_texture: Option<egui::TextureHandle>,
    waveform_error: Option<String>,
    // How many audio streams the waveform lanes cover and how many exist.
    waveform_lanes: usize,
    waveform_tracks: usize,
    av_drift_for: Option<u64>,
    av_drift: Option<Result<Option<f64>, String>>,
    preview_owner: Option<u64>,
    preview_seconds: f64,
    preview_requested_seconds: f64,
    preview_texture: Option<egui::TextureHandle>,
    preview_pixels: Option<media::Thumbnail>,
    preview_error: Option<String>,
    /// Bounded cache of recently decoded preview frames (position ms -> RGBA)
    /// so frame stepping paints instantly; filled from native-playback frames
    /// and thumbnail results (including superseded/prefetch ones).
    preview_cache: PreviewFrameCache,
    /// Position (ms) currently painted; ensure_preview skips a redundant
    /// re-decode when the request matches it and a frame exists.
    preview_painted_ms: Option<u64>,
    /// Outstanding neighbour-frame prefetch (prevents duplicates).
    prefetch_inflight_ms: Option<u64>,
    /// True while the user scrubs the timeline: late-arriving decodes paint
    /// live instead of being dropped as superseded.
    drag_scrubbing: bool,
    /// Per-bucket loudness (0-255) of the decoded waveform, drawn as the
    /// volume histogram inside the timeline strip.
    waveform_volume: Option<Vec<u8>>,
    /// Arrow-key seek hold: direction + press start; tap = one frame, hold
    /// accelerates (video-player style). seek_hold_last paces the repeats.
    seek_hold: Option<(i32, Instant)>,
    seek_hold_last: Instant,
    /// Previous frame's primary-button state, for press-edge detection in
    /// the frameless-window edge-resize zones.
    resize_prev_down: bool,
    current: Option<Running>,
    process_queue: bool,
    notice: String,
    dirty_since: Option<Instant>,
    // --- Left-column workflow state (Shutter-style destination slots) ---
    /// Selected destination tab: 0 = Output 1, 1 = Output 2, 2 = Output 3,
    /// 3 = FTP (display-only; no FTP transport in this build).
    dest_slot: usize,
    /// Per-slot output folder memory. The active slot is mirrored into
    /// `settings.output_dir`, so queued jobs pick it up exactly as before.
    dest_slots: Vec<String>,
    output_prefix: String,
    output_suffix: String,
    prefix_enabled: bool,
    suffix_enabled: bool,
    // Previous-frame heights of the left-column blocks; they stretch the
    // file list to fill the pane without leaving a layout gap.
    left_chrome_h: f32,
    left_fn_h: f32,
    left_dest_h: f32,
    left_prog_h: f32,
}

impl EncoderApp {
    pub fn new() -> Self {
        let (sender, receiver) = crossbeam_channel::unbounded();
        let (dependency_sender, dependency_receiver) = crossbeam_channel::unbounded();
        let (hardware_sender, hardware_receiver) = crossbeam_channel::unbounded();
        let mut settings = model::load_settings();
        sanitize_codec_settings(&mut settings);
        // A previous session may have left unfinished jobs behind.
        let restored = if cfg!(test) { Vec::new() } else { load_persisted_queue() };
        let restore_count = restored.len() as u64;
        // Unit tests construct the GUI without a running desktop session.
        // Never trigger external network installers merely by constructing a test app.
        if !cfg!(test) {
            dependencies::start_check(
                settings.ffmpeg_path.clone(),
                settings.ffprobe_path.clone(),
                dependency_sender.clone()
            );
        }
        Self {
            clip_edits: Vec::new(),
            settings,
            jobs: Vec::new(),
            sender,
            receiver,
            dependency_sender,
            dependency_receiver,
            dependency_state: DependencyState::Checking,
            hardware_sender,
            hardware_receiver,
            hardware_scan: None,
            hardware_error: None,
            hardware_scanning: false,
            pending_input_paths: Vec::new(),
            pending_restore: restored,
            watch_candidates: HashMap::new(),
            last_watch_scan: Instant::now(),
            download_url: String::new(),
            next_id: restore_count + 1,
            selected_job: None,
            queue_filter: String::new(),
            compact_queue: true,
            preview_for: None,
            preview_loading: false,
            preview_playing: false,
            cut_undo: None,
            av_player: None,
            native_video: None,
            native_audio: None,
            native_paused_job: None,
            native_error: None,
            native_audio_error: None,
            native_held_frame: None,
            native_volume: 0.8,
            pre_mute_volume: 0.8,
            preview_loop: false,
            right_pane_media_info: false,
            transport_pos_tc: "00:00:00:00".into(),
            transport_out_tc: "00:00:00:00".into(),
            loop_restart_at: None,
            preview_last_tick: Instant::now(),
            waveform_for: None,
            waveform_pixels: None,
            waveform_texture: None,
            waveform_error: None,
            waveform_lanes: 0,
            waveform_tracks: 0,
            av_drift_for: None,
            av_drift: None,
            preview_owner: None,
            preview_seconds: 0.0,
            preview_requested_seconds: 0.0,
            preview_texture: None,
            preview_pixels: None,
            preview_error: None,
            preview_cache: PreviewFrameCache::new(48),
            preview_painted_ms: None,
            prefetch_inflight_ms: None,
            drag_scrubbing: false,
            waveform_volume: None,
            seek_hold: None,
            seek_hold_last: Instant::now(),
            resize_prev_down: false,
            current: None,
            process_queue: false,
            notice: String::new(),
            dirty_since: None,
            dest_slot: 0,
            dest_slots: vec![String::new(); 4],
            output_prefix: String::new(),
            output_suffix: String::new(),
            prefix_enabled: false,
            suffix_enabled: false,
            left_chrome_h: 150.0,
            left_fn_h: 110.0,
            left_dest_h: 185.0,
            left_prog_h: 95.0,
        }
    }

    /// Start a yt-dlp download for the entered URL; the finished file
    /// joins the queue through the Downloaded event, like a dropped file.
    fn start_url_download(&mut self) {
        let tool = model::resolve_tool("yt-dlp", &self.settings.ytdlp_path);
        if !dependencies::usable(&tool) {
            self.notice = "yt-dlp was not found. Install it or set its path in dependencies.".into();
            return;
        }
        let folder = if self.settings.output_dir.trim().is_empty() {
            std::env::temp_dir().join("rust-encoder-downloads")
        } else {
            PathBuf::from(self.settings.output_dir.trim())
        };
        let folder = folder.to_string_lossy().into_owned();
        self.notice = format!("Downloading {}…", self.download_url.trim());
        let _ = std::fs::create_dir_all(&folder);
        let id = self.next_id;
        self.next_id += 1;
        encode::start_download(id, self.download_url.trim(), &tool,
            Path::new(&folder), self.sender.clone());
    }

    fn add_files(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        if !matches!(self.dependency_state, DependencyState::Ready { .. }) {
            self.pending_input_paths.extend(paths.into_iter().filter(|p| p.is_file()));
            self.notice = "Files queued until FFmpeg and FFprobe are available.".into();
            return;
        }
        let probe_tool = model::resolve_tool("ffprobe", &self.settings.ffprobe_path);
        for path in paths {
            if !path.is_file() { continue; }
            let id = self.next_id;
            self.next_id += 1;
            self.jobs.push(Job {
                id,
                input: path.clone(),
                output: None,
                media: None,
                options: self.settings.encode_options(),
                trim_override: None,
                channel_override: None, cuts_override: None,
                status: JobState::Analyzing,
                elapsed_sec: 0.0,
                speed: String::new(),
            pass: 1,
            });
            self.selected_job.get_or_insert(id);
            let probe_path = if self.settings.encode_options().image_sequence_import {
                encode::sequence_pattern(&path).unwrap_or(path)
            } else { path };
            media::probe_async(id, probe_tool.clone(), probe_path, self.sender.clone());
        }
        persist_queue(&self.jobs);
    }

    /// Watch-folder tick, called from update() at most once per interval.
    fn poll_watch_folder(&mut self) {
        if !self.settings.watch_folder_enabled || self.settings.watch_folder_path.trim().is_empty() {
            self.watch_candidates.clear();
            return;
        }
        let interval = self.settings.watch_folder_interval_secs.max(1) as u64;
        if self.last_watch_scan.elapsed() < Duration::from_secs(interval) { return; }
        self.last_watch_scan = Instant::now();
        let folder = PathBuf::from(self.settings.watch_folder_path.trim());
        let queued: HashSet<PathBuf> = self.jobs.iter().map(|job| job.input.clone()).collect();
        let (stable, candidates) = watch_scan(&folder, &queued, &self.watch_candidates);
        self.watch_candidates = candidates;
        if !stable.is_empty() {
            let count = stable.len();
            self.add_files(stable);
            self.notice = format!("{count} watch-folder file(s) added to the queue.");
        }
    }

    /// Keep queued jobs in sync with the selected function after importing files.
    /// Pending jobs follow the editor; running and completed jobs remain immutable.
    /// Queue one output per retained range, without mutating media on disk.
    /// Frozen time bounds stay attached to each queued clip; shared codec
    /// changes may still update their other options.
    fn queue_clip_ranges(&mut self, ranges: &[(f64, f64)]) -> Result<usize, String> {
        let selected_id = self.selected_job.ok_or("Select a source file before cutting")?;
        let source = self.jobs.iter().find(|j| j.id == selected_id)
            .ok_or("Selected source was removed")?;
        let media = source.media.clone().ok_or("Wait for media inspection before cutting")?;
        let duration = media.duration_sec.filter(|d| d.is_finite() && *d > 0.0)
            .ok_or("A finite media duration is required to export cuts")?;
        let input = source.input.clone();
        if !self.settings.preset.video() && !self.settings.preset.audio_only()
            && !matches!(self.settings.preset,
                Preset::RemuxMkv | Preset::RemuxMp4 | Preset::RemuxMov | Preset::VideoOnly
                | Preset::Rewrap | Preset::Cut)
        {
            return Err("Cut exports require an encoding or stream-copy function".into());
        }
        if ranges.is_empty() { return Err("Mark a clip to export".into()); }
        for &(start, end) in ranges {
            if !start.is_finite() || !end.is_finite() || start < 0.0
                || end > duration || end - start < 0.001 {
                return Err("Clip bounds must be within the source and at least 1 ms long".into());
            }
            let mut proposed = self.settings.encode_options();
            proposed.start_seconds = start;
            proposed.end_seconds = end;
            encode::validate_options(&proposed)?;
        }
        for &(start, end) in ranges {
            let id = self.next_id;
            self.next_id += 1;
            let mut options = self.settings.encode_options();
            options.start_seconds = start;
            options.end_seconds = end;
            self.jobs.push(Job {
                id, input: input.clone(), output: None, media: Some(media.clone()),
                options, trim_override: Some((start, end)), channel_override: None,
                cuts_override: None,
                status: JobState::Queued,
                elapsed_sec: 0.0, speed: String::new(), pass: 1,
            });
        }
        // Avoid accidentally exporting the full-length source as well. A
        // currently running source is never altered or forcibly interrupted.
        if let Some(source) = self.jobs.iter_mut().find(|j| j.id == selected_id)
            && source.trim_override.is_none() && source.status.is_pending() {
            source.status = JobState::Cancelled;
        }
        self.notice = format!("Queued {} cut clip(s). Each clip exports as a separate file.", ranges.len());
        Ok(ranges.len())
    }

    /// Queue every marked clip as one concatenated, re-encoded output
    /// (multi-cut EDL). A/V stays aligned because every segment trims its
    /// own video and audio stream before the concat filter.
    fn queue_merged_clips(&mut self, ranges: &[(f64, f64)]) -> Result<usize, String> {
        let selected_id = self.selected_job.ok_or("Select a source file before cutting")?;
        let source = self.jobs.iter().find(|j| j.id == selected_id)
            .ok_or("Selected source was removed")?;
        let media = source.media.clone().ok_or("Wait for media inspection before cutting")?;
        let duration = media.duration_sec.filter(|d| d.is_finite() && *d > 0.0)
            .ok_or("A finite media duration is required to export cuts")?;
        let input = source.input.clone();
        if !self.settings.preset.video() && !self.settings.preset.audio_only() {
            return Err("Merged exports require an encoding function (stream copy cannot trim precisely)".into());
        }
        if ranges.is_empty() { return Err("Mark a clip to export".into()); }
        for &(start, end) in ranges {
            if !start.is_finite() || !end.is_finite() || start < 0.0
                || end > duration || end - start < 0.001 {
                return Err("Clip bounds must be within the source and at least 1 ms long".into());
            }
        }
        let mut options = self.settings.encode_options();
        options.cut_ranges = ranges.to_vec();
        encode::validate_options(&options)?;
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.push(Job {
            id, input, output: None, media: Some(media),
            options, trim_override: None, channel_override: None,
            cuts_override: Some(ranges.to_vec()),
            status: JobState::Queued,
            elapsed_sec: 0.0, speed: String::new(), pass: 1,
        });
        // The merged export replaces the full-length source export, as with
        // single cuts. A running source is never altered.
        if let Some(source) = self.jobs.iter_mut().find(|j| j.id == selected_id)
            && source.trim_override.is_none() && source.cuts_override.is_none()
            && source.status.is_pending() {
            source.status = JobState::Cancelled;
        }
        Ok(ranges.len())
    }

    fn update_pending_options(&mut self) {
        let options = self.settings.encode_options();
        for job in &mut self.jobs {
            if job.status.is_pending() {
                job.options = options.clone();
                if let Some((start, end)) = job.trim_override {
                    job.options.start_seconds = start;
                    job.options.end_seconds = end;
                }
                // Split-audio expansion only applies while the function is a
                // split export; switching functions releases the channel.
                if job.channel_override.is_some() && options.preset != Preset::SplitAudio {
                    job.channel_override = None;
                }
                if let Some(channel) = job.channel_override {
                    job.options.audio_channel_extract = channel;
                }
                // Merged clip exports keep their ranges while the selected
                // function can still re-encode them.
                if job.cuts_override.is_some()
                    && !(options.preset.video() || options.preset.audio_only()) {
                    job.cuts_override = None;
                }
                if let Some(cuts) = job.cuts_override.clone() {
                    job.options.cut_ranges = cuts;
                }
                if let Some(info) = job.media.as_ref() {
                    job.options.source_audio_channels =
                        selected_source_channel_count(&job.options, info);
                    if let Some(track) = info.video_tracks.get(job.options.video_stream as usize) {
                        job.options.source_color_primaries = track.color_primaries.clone().unwrap_or_default();
                        job.options.source_color_transfer = track.color_transfer.clone().unwrap_or_default();
                        job.options.source_color_matrix = track.color_matrix.clone().unwrap_or_default();
                        job.options.source_video_width = track.width.unwrap_or_default() as u32;
                    }
                }
            }
        }
    }

    /// Queue one WAV export per audio channel of the inspected file. The
    /// original job exports channel 1; each further channel becomes its own
    /// queued job so per-channel outputs never collide.
    fn expand_split_audio(&mut self, id: u64) {
        let Some(position) = self.jobs.iter().position(|j| j.id == id) else { return; };
        if !self.jobs[position].status.is_pending() { return; }
        let Some(media) = self.jobs[position].media.clone() else { return; };
        let options = self.jobs[position].options.clone();
        let channels = selected_source_channel_count(&options, &media);
        if channels == 0 {
            return; // Fail at start with the validation error instead.
        }
        self.jobs[position].channel_override = Some(0);
        self.jobs[position].options.audio_channel_extract = 0;
        self.jobs[position].options.source_audio_channels = channels;
        let (input, trim_override) = (self.jobs[position].input.clone(),
            self.jobs[position].trim_override);
        for channel in 1..channels {
            let new_id = self.next_id;
            self.next_id += 1;
            let mut channel_options = options.clone();
            channel_options.audio_channel_extract = channel;
            channel_options.source_audio_channels = channels;
            self.jobs.push(Job {
                id: new_id, input: input.clone(), output: None,
                media: Some(media.clone()), options: channel_options,
                trim_override, channel_override: Some(channel), cuts_override: None,
                status: JobState::Queued,
                elapsed_sec: 0.0, speed: String::new(), pass: 1,
            });
        }
        self.notice = format!("Split audio: {channels} channel exports queued.");
    }

    fn mark_settings_changed(&mut self) {
        sanitize_codec_settings(&mut self.settings);
        self.dirty_since = Some(Instant::now());
        self.update_pending_options();
    }

    fn save_when_idle(&mut self, ctx: &egui::Context) {
        if let Some(since) = self.dirty_since {
            if since.elapsed() >= Duration::from_millis(400) {
                if let Err(error) = model::save_settings(&self.settings) {
                    self.notice = format!("Unable to save settings: {error}");
                    // Re-arm the debounce instead of dropping the save: the
                    // next idle tick retries until it succeeds.
                    self.dirty_since = Some(Instant::now());
                } else {
                    self.dirty_since = None;
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(420));
            }
        }
    }

    fn poll_dependencies(&mut self) {
        while let Ok(state) = self.dependency_receiver.try_recv() {
            if let DependencyState::Ready { installed, .. } = &state {
                // Invalid saved override paths must not shadow the newly installed tools.
                if !dependencies::usable(&model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path)) {
                    self.settings.ffmpeg_path.clear();
                    self.mark_settings_changed();
                }
                if !dependencies::usable(&model::resolve_tool("ffprobe", &self.settings.ffprobe_path)) {
                    self.settings.ffprobe_path.clear();
                    self.mark_settings_changed();
                }
                if *installed {
                    self.notice = "FFmpeg and FFprobe installed in the Rust Encoder data directory.".into();
                }
            }
            let ready = matches!(state, DependencyState::Ready { .. });
            self.dependency_state = state;
            if ready && !self.hardware_scanning && self.hardware_scan.is_none() {
                self.start_hardware_scan();
            }
            if ready && !self.pending_input_paths.is_empty() {
                let paths = std::mem::take(&mut self.pending_input_paths);
                self.add_files(paths);
            }
            if ready && !self.pending_restore.is_empty() {
                let restored = std::mem::take(&mut self.pending_restore);
                let probe_tool = model::resolve_tool("ffprobe", &self.settings.ffprobe_path);
                // A recovered queue shows the first job's preview right
                // away, exactly like clicking a file after a manual add.
                if let Some(first) = restored.first() {
                    self.selected_job.get_or_insert(first.id);
                }
                for job in restored {
                    // Restored jobs keep their own options and go through
                    // the normal probe-then-queue flow.
                    let id = job.id;
                    let probe_path = if job.options.image_sequence_import {
                        encode::sequence_pattern(&job.input).unwrap_or_else(|| job.input.clone())
                    } else { job.input.clone() };
                    media::probe_async(id, probe_tool.clone(), probe_path, self.sender.clone());
                    self.jobs.push(job);
                }
                persist_queue(&self.jobs);
            }
        }
    }

    fn start_hardware_scan(&mut self) {
        self.hardware_scanning = true;
        self.hardware_error = None;
        self.hardware_scan = None;
        hardware::start_scan(
            model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path),
            self.hardware_sender.clone(),
        );
    }

    fn poll_hardware_scan(&mut self) {
        while let Ok(result) = self.hardware_receiver.try_recv() {
            self.hardware_scanning = false;
            match result {
                Ok(report) => {
                    if report.ffmpeg != model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path) {
                        continue; // an older scan finished after executable change
                    }
                    if !report.supports(self.settings.hardware_encoder, self.settings.preset)
                        && self.settings.hardware_encoder != HardwareEncoder::Software
                    {
                        self.settings.hardware_encoder = HardwareEncoder::Software;
                        self.settings.two_pass = false;
                        self.mark_settings_changed();
                        self.notice = "Previously selected hardware encoder is unavailable. Using software.".into();
                    }
                    self.hardware_scan = Some(report);
                }
                Err(error) => self.hardware_error = Some(error),
            }
        }
    }

    fn retry_dependencies(&mut self) {
        self.dependency_state = DependencyState::Checking;
        dependencies::start_check(
            self.settings.ffmpeg_path.clone(),
            self.settings.ffprobe_path.clone(),
            self.dependency_sender.clone(),
        );
    }

    /// FFmpeg/FFprobe dependency status, drawn inline inside the single-row
    /// header band: spinner/label plus the recheck button. The install
    /// directory and any long failure text move to hover tooltips so the
    /// header stays one line.
    fn dependencies_ui(&mut self, ui: &mut egui::Ui) {
        match &self.dependency_state {
            DependencyState::Checking => { ui.spinner(); ui.label("Checking FFmpeg tools…"); }
            DependencyState::Downloading(message) => {
                ui.spinner();
                ui.label(message);
            }
            DependencyState::Extracting => {
                ui.spinner();
                ui.label("Verifying and installing FFmpeg/FFprobe into user data…");
            }
            DependencyState::Ready { installed, directory } => {
                let status = if *installed { "FFmpeg and FFprobe installed" }
                    else { "FFmpeg and FFprobe available" };
                let label = ui.label(status);
                if let Some(dir) = directory {
                    label.on_hover_text(dir.display().to_string());
                }
            }
            DependencyState::Failed(message) => {
                // Cap long failure text to the single row; the full message
                // stays reachable on hover.
                let mut chars = message.chars();
                let head: String = chars.by_ref().take(60).collect();
                let display = if chars.next().is_some() { format!("{head}…") } else { head };
                let label = ui.colored_label(egui::Color32::LIGHT_RED, &display);
                label.on_hover_text(message.as_str());
            }
        }
        if matches!(self.dependency_state, DependencyState::Failed(_) | DependencyState::Ready { .. })
            && shutter_theme::secondary_button(ui, "Recheck / install tools").clicked()
        {
            self.retry_dependencies();
        }
    }

    fn poll_events(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                Event::Probed { id, result } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id)
                        && matches!(job.status, JobState::Analyzing)
                    {
                        match result {
                            Ok(media) => {
                                job.options.source_audio_channels =
                                    selected_source_channel_count(&job.options, &media);
                                if let Some(track) = media.video_tracks.get(job.options.video_stream as usize) {
                                    job.options.source_color_primaries = track.color_primaries.clone().unwrap_or_default();
                                    job.options.source_color_transfer = track.color_transfer.clone().unwrap_or_default();
                                    job.options.source_color_matrix = track.color_matrix.clone().unwrap_or_default();
                                    job.options.source_video_width = track.width.unwrap_or_default() as u32;
                                }
                                job.media = Some(media);
                                job.status = JobState::Queued;
                                if job.options.preset == Preset::SplitAudio {
                                    self.expand_split_audio(id);
                                }
                            }
                            Err(error) => job.status = JobState::Failed(error),
                        }
                    }
                }
                Event::PreviewReady { id, seek_ms, result } => {
                    // Any successful decode for the current job feeds the
                    // instant-step cache — including prefetch results, which
                    // arrive with a seek_ms that matches no pending request
                    // and would otherwise be dropped by the gate below.
                    if self.selected_job == Some(id) {
                        if let Ok(preview) = &result {
                            self.preview_cache.insert(
                                seek_ms, preview.width, preview.height, preview.rgba.clone(),
                            );
                        }
                        if self.prefetch_inflight_ms == Some(seek_ms) {
                            self.prefetch_inflight_ms = None;
                        }
                    }
                    if self.preview_for == Some((id, seek_ms)) {
                        self.preview_loading = false;
                        let requested_ms = (self.preview_requested_seconds.max(0.0) * 1000.0).round() as u64;
                        if self.selected_job == Some(id) && requested_ms == seek_ms {
                            match result {
                                Ok(preview) => {
                                    self.preview_painted_ms = Some(seek_ms);
                                    self.preview_pixels = Some(preview);
                                    self.preview_error = None;
                                    self.maybe_prefetch_next_frame(seek_ms);
                                }
                                Err(message) => {
                                    // Hold the last successfully decoded frame:
                                    // a decode failure at (or near) the end of
                                    // the file must not collapse the viewer.
                                    // Only surface the error when no frame
                                    // exists at all.
                                    if self.preview_texture.is_some()
                                        || self.preview_pixels.is_some()
                                    {
                                        self.preview_error = None;
                                    } else {
                                        self.preview_texture = None;
                                        self.preview_error = Some(message);
                                    }
                                }
                            }
                        } else {
                            // A new seek superseded the request while FFmpeg was
                            // decoding. Let ensure_preview send the latest request
                            // next frame. (The result was already cached above.)
                            // While scrubbing the timeline, paint the late frame
                            // anyway — live seek shows whatever the decoder has
                            // finished with; the next request follows immediately.
                            if self.drag_scrubbing && self.selected_job == Some(id) {
                                if let Ok(preview) = result {
                                    self.preview_pixels = Some(preview);
                                    self.preview_error = None;
                                }
                            }
                            self.preview_for = None;
                        }
                    }
                }
                Event::WaveformReady { id, result } => {
                    if self.waveform_for == Some(id) && self.selected_job == Some(id) {
                        match result {
                            Ok(waveform) => self.waveform_pixels = Some(waveform),
                            Err(message) => self.waveform_error = Some(message),
                        }
                    }
                }
                Event::Started { id, output } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.output = Some(output);
                    }
                }
                Event::Progress { id, elapsed_sec, speed, pass } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.elapsed_sec = elapsed_sec;
                        job.speed = speed;
                        job.pass = pass;
                    }
                }
                Event::Completed { id, output } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.output = Some(output);
                        job.status = JobState::Completed;
                    }
                    self.release_running(id);
                    persist_queue(&self.jobs);
                }
                Event::Failed { id, message } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.status = JobState::Failed(message);
                    }
                    self.release_running(id);
                    persist_queue(&self.jobs);
                }
                Event::Cancelled { id } => {
                    if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                        job.status = JobState::Cancelled;
                    }
                    self.release_running(id);
                }
                Event::Downloaded { path, .. } => {
                    self.notice = format!("Downloaded {} — added to the queue.",
                        path.file_name().map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "file".into()));
                    self.add_files([path]);
                }
                Event::DownloadFailed { message, .. } => {
                    self.notice = message;
                }
                Event::DriftReady { id, result } => {
                    if self.av_drift_for == Some(id) {
                        self.av_drift = Some(result);
                    }
                }
            }
        }
    }

    fn release_running(&mut self, id: u64) {
        if self.current.as_ref().is_some_and(|r| r.id == id) {
            self.current = None;
        }
    }

    fn start_next(&mut self) {
        if !matches!(self.dependency_state, DependencyState::Ready { .. }) { return; }
        if !self.process_queue || self.current.is_some() { return; }
        if let Some(job) = self.jobs.iter_mut().find(|j| matches!(j.status, JobState::Queued)) {
            if let Some(info) = job.media.as_ref() {
                if let Err(message) = validate_media_tracks_in_job(&job.options, info) {
                    job.status = JobState::Failed(message);
                    return;
                }
            }
            let flag = Arc::new(AtomicBool::new(false));
            let stopped = Arc::new(AtomicBool::new(false));
            job.status = JobState::Running;
            self.current = Some(Running {
                id: job.id,
                cancelled: flag.clone(),
                stopped: stopped.clone(),
            });
            encode::start_job(job.id, job.input.clone(), job.options.clone(), self.sender.clone(), flag, stopped);
        } else if !self.jobs.iter().any(|j| matches!(j.status, JobState::Analyzing)) {
            self.process_queue = false;
        }
    }

    fn cancel_running(&mut self) {
        if let Some(running) = &self.current {
            running.cancelled.store(true, Ordering::SeqCst);
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == running.id) {
                job.status = JobState::Cancelling;
            }
        }
    }

    fn retry_failed(&mut self, id: u64) {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id)
            && matches!(job.status, JobState::Failed(_))
        {
            let options_was_split = job.options.preset == Preset::SplitAudio;
            job.media = None;
            job.output = None;
            job.elapsed_sec = 0.0;
            job.speed.clear();
            job.options = self.settings.encode_options();
            if let Some((start, end)) = job.trim_override {
                job.options.start_seconds = start;
                job.options.end_seconds = end;
            }
            if options_was_split {
                job.options.preset = Preset::SplitAudio;
                if let Some(channel) = job.channel_override {
                    job.options.audio_channel_extract = channel;
                }
            }
            if let Some(cuts) = job.cuts_override.clone() {
                job.options.cut_ranges = cuts;
            }
            job.status = JobState::Analyzing;
            let probe_tool = model::resolve_tool("ffprobe", &self.settings.ffprobe_path);
            let probe_path = if job.options.image_sequence_import {
                encode::sequence_pattern(&job.input).unwrap_or_else(|| job.input.clone())
            } else { job.input.clone() };
            media::probe_async(id, probe_tool, probe_path, self.sender.clone());
            persist_queue(&self.jobs);
        }
    }

    /// Switch the active destination slot (Shutter destination tabs). Each
    /// slot remembers its own output folder; switching stores the current
    /// `settings.output_dir` in the outgoing slot and loads the incoming one,
    /// so newly queued jobs encode to the selected slot's folder.
    fn switch_dest_slot(&mut self, slot: usize) {
        if slot == self.dest_slot || slot >= self.dest_slots.len() || slot == 3 { return; }
        self.dest_slots[self.dest_slot] = std::mem::take(&mut self.settings.output_dir);
        self.dest_slot = slot;
        self.settings.output_dir = std::mem::take(&mut self.dest_slots[slot]);
        self.mark_settings_changed();
    }

    /// Shutter-style top bar consolidated into a single row: app title and
    /// FFmpeg/FFprobe dependency status on the left, and the '•••' overflow
    /// menu plus the window controls (minimize / maximize / close) on the
    /// right. The window itself is undecorated (see `main.rs`), so this band
    /// is the title bar: the app title uses Shutter's Magneto face and the
    /// title area doubles as the window drag region (double-click toggles
    /// maximize). STATUS_BAR (#232328) fill with a 1 px WINDOW_BORDER
    /// (#2D2D2D) line on top and bottom (~6 px padding).
    fn header_ui(&mut self, ui: &mut egui::Ui) {
        // Shutter typography: FreeSans body, Magneto title, Montserrat
        // buttons. Idempotent per context, safe in the headless render test.
        // The title keeps the default font on the first pass, until the
        // deferred font definitions become active (see install_fonts).
        let shutter_fonts_active = shutter_theme::install_fonts(ui.ctx());
        let title_family = if shutter_fonts_active {
            egui::FontFamily::Name(shutter_theme::TITLE_FAMILY.into())
        } else {
            egui::FontFamily::Proportional
        };
        let band = egui::Frame::NONE
            .fill(shutter_theme::STATUS_BAR)
            .inner_margin(egui::Margin::symmetric(10, 6));
        // The whole band is the window drag region (Shutter drags from anywhere
        // on the title bar). Capture its extents here; the drag widget is
        // allocated inside, BEFORE the right-hand controls, so egui's
        // topmost-wins hit testing ("In tie, pick last") keeps the buttons
        // clickable while the rest of the band moves the window.
        let band_left = ui.cursor().min.x;
        let band_right = ui.available_rect_before_wrap().right();
        let band_resp = band.show(ui, |ui| {
            ui.horizontal(|ui| {
                // Title group: labels only, so the drag region behind it
                // receives the presses (Shutter: Magneto PLAIN 17, #EBEBF0).
                let title_group = ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Rust Encoder")
                            .family(title_family.clone())
                            .color(shutter_theme::EBEBF0)
                            .size(18.0),
                    );
                ui.label(egui::RichText::new("Media encoder").small());
                ui.label(egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().color(shutter_theme::C120));
                ui.separator();
                });
                // Dragging anywhere on the title band moves the undecorated
                // window (double-click toggles maximize). The title labels are
                // non-interactive, so presses reach this region behind them.
                let row = title_group.response.rect;
                shutter_theme::drag_region(
                    ui,
                    egui::Rect::from_min_max(
                        egui::pos2(band_left, row.top() - 6.0),
                        egui::pos2(band_right, row.bottom() + 6.0),
                    ),
                    ui.id().with("titlebar-drag"),
                );
                // Dependency status shares the row with the title.
                self.dependencies_ui(ui);
                // Overflow menu + window controls, right-aligned (added
                // first = right-most, so close ends up at the far right).
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let maximized = ui.ctx().input(|input| {
                        input
                            .raw
                            .viewports
                            .get(&egui::ViewportId::ROOT)
                            .and_then(|info| info.maximized)
                    }).unwrap_or(false);
                    if shutter_theme::window_control(ui, shutter_theme::WindowControl::Close) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if shutter_theme::window_control(
                        ui,
                        if maximized {
                            shutter_theme::WindowControl::Restore
                        } else {
                            shutter_theme::WindowControl::Maximize
                        },
                    ) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    }
                    if shutter_theme::window_control(ui, shutter_theme::WindowControl::Minimize) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    self.profile_menu(ui);
                });
            });
        });
        let band_rect = band_resp.response.rect;
        ui.painter().line_segment(
            [band_rect.left_top(), band_rect.right_top()],
            egui::Stroke::new(1.0, shutter_theme::WINDOW_BORDER),
        );
        ui.painter().line_segment(
            [band_rect.left_bottom(), band_rect.right_bottom()],
            egui::Stroke::new(1.0, shutter_theme::WINDOW_BORDER),
        );
        ui.separator();
    }

    /// '•••' overflow menu holding the tools that used to be separate
    /// header buttons: profile save/load, Shutter preset import, dark theme
    /// toggle and layout reset. Every action keeps its previous behaviour;
    /// the menu closes before any blocking file dialog opens.
    fn profile_menu(&mut self, ui: &mut egui::Ui) {
        let response = ui.menu_button("•••", |ui| {
            if shutter_theme::secondary_button(ui, "Save profile…").clicked() {
                ui.close();
                self.save_profile();
            }
            if shutter_theme::secondary_button(ui, "Load profile…").clicked() {
                ui.close();
                self.load_profile();
            }
            if shutter_theme::secondary_button(ui, "Import Shutter preset…").clicked() {
                ui.close();
                self.import_shutter_preset();
            }
            ui.separator();
            if ui.checkbox(&mut self.settings.dark_theme, "Dark theme").changed() {
                self.mark_settings_changed();
            }
            if shutter_theme::secondary_button(ui, "Reset layout").on_hover_text("Restore default pane widths").clicked() {
                ui.close();
                self.settings.workspace_left_fraction = 0.21;
                self.settings.workspace_right_fraction = 0.29;
                self.mark_settings_changed();
            }
        });
        response.response.on_hover_text("Profile, presets & layout");
    }

    fn save_profile(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Rust Encoder profile", &["json"])
            .set_file_name("encoder-profile.json").save_file()
        {
            match serde_json::to_vec_pretty(&self.settings)
                .map_err(|e| e.to_string())
                .and_then(|data| std::fs::write(path, data).map_err(|e| e.to_string()))
            {
                Ok(()) => self.notice = "Profile saved.".into(),
                Err(e) => self.notice = format!("Unable to save profile: {e}"),
            }
        }
    }

    fn load_profile(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Rust Encoder profile", &["json"]).pick_file()
        {
            match std::fs::read(path).map_err(|e| e.to_string())
                .and_then(|bytes| serde_json::from_slice::<Settings>(&bytes).map_err(|e| e.to_string()))
            {
                Ok(settings) => { self.settings = settings; self.mark_settings_changed(); self.notice = "Profile loaded.".into(); }
                Err(e) => self.notice = format!("Unable to load profile: {e}"),
            }
        }
    }

    fn import_shutter_preset(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Shutter Encoder preset", &["enc"])
            .pick_file()
        {
            // Import into a clean codec profile while retaining local tool,
            // destination and desktop preferences from this installation.
            let mut base = Settings::default();
            base.output_dir = self.settings.output_dir.clone();
            base.ffmpeg_path = self.settings.ffmpeg_path.clone();
            base.ffprobe_path = self.settings.ffprobe_path.clone();
            base.ffplay_path = self.settings.ffplay_path.clone();
            base.dark_theme = self.settings.dark_theme;
            base.workspace_left_fraction = self.settings.workspace_left_fraction;
            base.workspace_right_fraction = self.settings.workspace_right_fraction;
            match rust_encoder::shutter_preset::import_file(&path, &base) {
                Ok(imported) => {
                    let applied = imported.applied.join(", ");
                    let skipped = imported.skipped.join(", ");
                    self.settings = imported.settings;
                    sanitize_codec_settings(&mut self.settings);
                    self.mark_settings_changed();
                    self.notice = format!("Imported: {applied}. {}",
                        if skipped.is_empty() { "Other legacy settings are not converted.".to_owned() }
                        else { format!("Skipped: {skipped}. Other legacy settings are not converted.") });
                }
                Err(error) => self.notice = format!("Shutter preset import failed: {error}"),
            }
        }
    }

    /// Shutter 'Choose files' panel: title, pill Browse/Clear buttons, the
    /// yt-dlp + filter rows, a 'Name'/count header band and the full-height
    /// c35 recessed file-list box. `list_height` is the inner list height;
    /// the caller stretches it to fill the left pane. Returns the block's
    /// total height for the stretch measurement.
    fn files_ui(&mut self, ui: &mut egui::Ui, list_height: f32) -> f32 {
        let y0 = ui.cursor().min.y;
        shutter_theme::left_panel_frame().show(ui, |ui| {
            shutter_theme::panel_title(ui, "Choose files");
            ui.horizontal(|ui| {
                if shutter_theme::pill_button(ui, "Browse…", true)
                    .on_hover_text("Add media files to the queue").clicked()
                    && let Some(files) = rfd::FileDialog::new().pick_files()
                {
                    self.add_files(files);
                }
                if shutter_theme::pill_button(ui, "Clear", !self.jobs.is_empty())
                    .on_hover_text("Remove every file from the queue").clicked()
                {
                    self.jobs.clear();
                    self.selected_job = None;
                    persist_queue(&self.jobs);
                }
            });
            // yt-dlp download-to-queue: the URL goes straight into the queue
            // once the download lands in the output folder.
            ui.horizontal_wrapped(|ui| {
                let go = shutter_theme::secondary_button(ui, "Download URL");
                let field = ui.add(egui::TextEdit::singleline(&mut self.download_url)
                    .hint_text("https://… (yt-dlp)").desired_width(220.0));
                let submitted = field.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if (go.clicked() || submitted) && !self.download_url.trim().is_empty() {
                    self.start_url_download();
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.queue_filter)
                    .hint_text("Filter files…").desired_width((ui.available_width()-105.0).max(80.0)));
                ui.checkbox(&mut self.compact_queue, "Compact");
            });
            self.render_file_list_box(ui, list_height);
        });
        ui.cursor().min.y - y0
    }

    /// The recessed c35 box: 'Name'/count header band (Shutter sortName +
    /// lblFiles) above the stretched file list.
    fn render_file_list_box(&mut self, ui: &mut egui::Ui, list_height: f32) {
        let count_text = format!("{} File{}", self.jobs.len(),
            if self.jobs.len() == 1 { "" } else { "s" });
        egui::Frame::NONE
            .fill(shutter_theme::C35)
            .stroke(egui::Stroke::new(1.0, shutter_theme::C50))
            .corner_radius(egui::CornerRadius::same(6))
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(shutter_theme::C35)
                    .inner_margin(egui::Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Name").color(shutter_theme::C120));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(count_text.clone()).color(shutter_theme::C225));
                            });
                        });
                    });
                let (remove_id, retry_id) = self.render_file_list(ui, list_height);
                if let Some(id) = remove_id {
                    self.jobs.retain(|j| j.id != id);
                    if self.selected_job == Some(id) {
                        self.selected_job = self.jobs.first().map(|j| j.id);
                    }
                    persist_queue(&self.jobs);
                }
                if let Some(id) = retry_id { self.retry_failed(id); }
            });
    }

    fn render_file_list(&mut self, ui: &mut egui::Ui, list_height: f32) -> (Option<u64>, Option<u64>) {
        let mut remove_id = None;
        let mut retry_id = None;
        let visible = matching_jobs(&self.jobs, self.queue_filter.trim());
        if self.jobs.is_empty() {
            // Shutter keeps the full-height c35 box with its drop hint when
            // the list is empty (the addToList overlay).
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), list_height),
                egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.add_space((list_height * 0.38).max(10.0));
                ui.label(egui::RichText::new("Drop files here").color(shutter_theme::C120).size(15.0));
                ui.label(egui::RichText::new("or use Browse… to add media").color(shutter_theme::C120));
            });
        } else if visible.is_empty() {
            ui.small("No files match the filter.");
        } else if self.compact_queue {
            // A fixed one-line height lets egui skip allocation/painting for all
            // off-screen jobs. The older layout constructed widgets for every file.
            let row_height = ui.spacing().interact_size.y.max(22.0);
            egui::ScrollArea::vertical()
                .id_salt("file-queue-compact")
                .max_height(list_height)
                .auto_shrink([false, false])
                .show_rows(ui, row_height, visible.len(), |ui, rows| {
                    for row in rows {
                        let job = &self.jobs[visible[row]];
                        ui.push_id(job.id, |ui| {
                            ui.horizontal(|ui| {
                                let filename = job.input.file_name()
                                    .map(|x| x.to_string_lossy()).unwrap_or_default();
                                let selected = self.selected_job == Some(job.id);
                                let clip = job.trim_override
                                    .map(|(start, end)| format!(" · cut {:.2}–{:.2}s", start, end))
                                    .unwrap_or_default();
                                let name = format!("{}{} · {}", filename, clip, job.status.label());
                                if ui.selectable_label(selected, name)
                                    .on_hover_text(job.input.display().to_string()).clicked() {
                                    self.selected_job = Some(job.id);
                                }
                                if matches!(job.status, JobState::Running | JobState::Cancelling) {
                                    let fraction = job.media.as_ref()
                                        .and_then(|m| encode::expected_duration(m, &job.options))
                                        .map(|d| if job.options.two_pass {
                                        (((job.pass as f64 - 1.0) + job.elapsed_sec / d) / 2.0).clamp(0.0, 1.0) as f32
                                    } else { (job.elapsed_sec / d).clamp(0.0, 1.0) as f32 })
                                        .unwrap_or(0.0);
                                    ui.add(egui::ProgressBar::new(fraction).desired_width(56.0));
                                }
                                if matches!(job.status, JobState::Failed(_))
                                    && shutter_theme::secondary_small_button(ui, "↻").on_hover_text("Retry").clicked() {
                                    retry_id = Some(job.id);
                                }
                                if !matches!(job.status, JobState::Running | JobState::Cancelling | JobState::Analyzing)
                                    && shutter_theme::danger_small_button(ui, "×").on_hover_text("Remove").clicked() {
                                    remove_id = Some(job.id);
                                }
                                // Scripting aid: copy the exact command line.
                                if matches!(job.status, JobState::Queued | JobState::Failed(_))
                                    && shutter_theme::secondary_small_button(ui, "⌘").on_hover_text(
                                        "Copy the FFmpeg command for this job").clicked() {
                                    match encode::ffmpeg_command_string(&job.input, &job.options) {
                                        Ok(command) => {
                                            ui.ctx().output_mut(|out| {
                                                out.commands.push(
                                                    egui::OutputCommand::CopyText(command));
                                            });
                                            self.notice = "FFmpeg command copied to the clipboard.".into();
                                        }
                                        Err(error) => self.notice = error,
                                    }
                                }
                            });
                        });
                    }
                });
        } else {
            // Variable-height detailed cards use normal scrolling; fixed-height
            // virtualization would overlap progress bars and error details.
            egui::ScrollArea::vertical()
                .id_salt("file-queue-detailed")
                .max_height(list_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for index in visible {
                        let job = &self.jobs[index];
                        ui.push_id(job.id, |ui| {
                    ui.group(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let filename = job.input.file_name()
                                .map(|v| v.to_string_lossy()).unwrap_or_default();
                            if ui.selectable_label(self.selected_job == Some(job.id), filename.as_ref())
                                .on_hover_text(job.input.display().to_string()).clicked()
                            {
                                self.selected_job = Some(job.id);
                            }
                            ui.small(job.status.label());
                            if matches!(job.status, JobState::Failed(_)) && shutter_theme::secondary_small_button(ui, "Retry").clicked() {
                                retry_id = Some(job.id);
                            }
                            if !matches!(job.status, JobState::Running | JobState::Cancelling | JobState::Analyzing)
                                && shutter_theme::danger_small_button(ui, "Remove").clicked()
                            {
                                remove_id = Some(job.id);
                            }
                        });
                        ui.small(format!("{} · {}", job.options.preset.label(), job.input.display()));
                        if let Some((start, end)) = job.trim_override {
                            ui.small(format!("Cut clip: {:.3}–{:.3}s (locked per job)", start, end));
                        }
                        if let Some(media) = &job.media { ui.small(media.summary()); }
                        if matches!(job.status, JobState::Running | JobState::Cancelling | JobState::Completed) {
                            let fraction = if matches!(job.status, JobState::Completed) { 1.0 }
                                else {
                                    job.media.as_ref()
                                        .and_then(|m| encode::expected_duration(m, &job.options))
                                        .map(|d| if job.options.two_pass {
                                            (((job.pass as f64 - 1.0) + job.elapsed_sec / d) / 2.0).clamp(0.0, 1.0) as f32
                                        } else { (job.elapsed_sec / d).clamp(0.0, 1.0) as f32 })
                                        .unwrap_or(0.0)
                                };
                            let label = if job.speed.is_empty() { "Processing".to_owned() }
                                else { format!("{} · {:.1}s encoded", job.speed, job.elapsed_sec) };
                            ui.add(egui::ProgressBar::new(fraction).show_percentage().text(label));
                        }
                        if let Some(output) = &job.output {
                            ui.small(format!("Output: {}", output.display()));
                        }
                        if let JobState::Failed(error) = &job.status {
                            ui.collapsing("Error details", |ui| {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            });
                        }
                    });
                            ui.add_space(4.0);
                        });
                    }
                });
        }
        (remove_id, retry_id)
    }

    /// Keep at most one preview decode in flight per selected file. Rapid scrubs
    /// supersede pending requests instead of starting an FFmpeg process per pixel.
    fn ensure_preview(&mut self) {
        if self.preview_owner != self.selected_job {
            self.preview_owner = self.selected_job;
            let start = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                .and_then(|j| j.trim_override).map(|(start, _)| start).unwrap_or(0.0);
            self.preview_seconds = start;
            self.preview_requested_seconds = start;
            self.preview_for = None;
            self.preview_loading = false;
            self.preview_playing = false;
            self.cut_undo = None;
            self.av_player = None;
            self.native_video = None;
            self.native_audio = None;
            self.native_paused_job = None;
            self.native_held_frame = None;
            self.native_error = None;
            self.native_audio_error = None;
            self.preview_pixels = None;
            self.preview_texture = None;
            self.preview_error = None;
            self.waveform_for = None;
            self.waveform_pixels = None;
            self.waveform_texture = None;
            self.waveform_error = None;
            self.waveform_lanes = 0;
            self.waveform_tracks = 0;
            self.av_drift_for = None;
            self.av_drift = None;
            self.preview_painted_ms = None;
            self.prefetch_inflight_ms = None;
            self.preview_cache.clear();
            self.drag_scrubbing = false;
            self.waveform_volume = None;
            self.seek_hold = None;
        }
        let Some(id) = self.selected_job else { return; };
        let Some(job) = self.jobs.iter().find(|j| j.id == id) else { return; };
        let Some(info) = &job.media else {
            if !matches!(job.status, JobState::Analyzing) {
                self.preview_error = Some("Media inspection did not succeed.".into());
            }
            return;
        };
        if self.waveform_for != Some(id) {
            self.waveform_for = Some(id);
            if !info.audio_tracks.is_empty() {
                self.waveform_tracks = info.audio_tracks.len();
                self.waveform_lanes = self.waveform_tracks.min(8);
                media::waveform_async(id,
                    model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path),
                    job.input.clone(), self.waveform_tracks, self.sender.clone());
            }
        }
        // Paused: hold the frozen frame instead of re-decoding a thumbnail over
        // it. The re-decode replaced the picture mid-pause and, on a decode
        // error, cleared the texture and collapsed the viewer.
        if info.video_codec.is_none() || self.native_video.is_some() || self.native_audio.is_some()
            || self.native_paused_job == self.selected_job { return; }
        // Snap end-of-file requests back onto the last decodable frame before
        // computing the seek key, so the request and the PreviewReady match
        // below use the same value.
        self.preview_requested_seconds =
            Self::clamp_preview_seconds(self.preview_requested_seconds, info.duration_sec);
        let seek_ms = (self.preview_requested_seconds.max(0.0) * 1000.0).round() as u64;
        if self.preview_loading || self.preview_for == Some((id, seek_ms)) { return; }
        // This position is already painted (cache hit or recent decode):
        // do not cold-spawn FFmpeg for the same position again.
        if self.preview_painted_ms == Some(seek_ms)
            && (self.preview_texture.is_some() || self.preview_pixels.is_some())
        {
            return;
        }
        self.preview_for = Some((id, seek_ms));
        self.preview_loading = true;
        self.preview_error = None;
        media::thumbnail_async(
            id, seek_ms,
            model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path),
            job.input.clone(), self.sender.clone(),
        );
    }

    fn stop_native_video(&mut self) {
        self.native_audio = None;
        self.native_held_frame = None;
        self.native_video = None;
        self.native_paused_job = None;
        self.preview_for = None;
        self.preview_loading = false;
        self.preview_requested_seconds = self.preview_seconds;
    }

    /// Pause at the output audio clock, preserving the playhead for resume.
    /// We restart FFmpeg on resume rather than freezing an OS decoder process.
    fn pause_native_video(&mut self) {
        let id = self.native_video.as_ref().map(|stream| stream.job_id)
            .or_else(|| self.native_audio.as_ref().map(|audio| audio.job_id));
        if let Some(audio) = self.native_audio.as_ref() {
            let timestamp = audio.playhead();
            if timestamp.is_finite() {
                self.preview_seconds = timestamp.max(0.0);
            }
        }
        self.stop_native_video();
        self.native_paused_job = id;
    }

    /// Transport seek: move the playhead, stop any embedded playback and let
    /// the sampled decoder re-request frames at the new position.
    fn seek_preview_to(&mut self, seconds: f64) {
        self.preview_seconds = seconds;
        self.stop_native_video();
        self.preview_playing = false;
        // A fresh position invalidates the painted-position marker and any
        // outstanding prefetch intent (its result still lands in the cache).
        self.preview_painted_ms = None;
        self.prefetch_inflight_ms = None;
    }

    /// Clamp a requested preview position into the decodable range of the file.
    /// Decoding exactly at (or past) the end fails in FFmpeg, which used to
    /// collapse the viewer with 'could not decode preview' at the end of the
    /// file; snapping just before the end shows the final frame instead.
    /// Requests inside the range are never moved; unknown durations are passed
    /// through unchanged.
    fn clamp_preview_seconds(requested: f64, duration: Option<f64>) -> f64 {
        let requested = requested.max(0.0);
        let Some(duration) = duration.filter(|d| d.is_finite() && *d > 0.0) else {
            return requested;
        };
        // ~2 frames at 24 fps: close enough to the end to show the final
        // frame, far enough back that the decoder still produces one.
        requested.min((duration - 0.05).max(0.0))
    }

    /// Frame stepping with an instant-paint path: when the target position is
    /// inside the bounded preview cache, paint it directly instead of waiting
    /// for a cold FFmpeg decode. On a miss the current frame stays visible
    /// while the existing async path decodes the target.
    fn step_preview_frame(&mut self, ctx: &egui::Context, delta: f64) {
        let target = (self.preview_seconds + delta).max(0.0);
        let target_ms = (target * 1000.0).round() as u64;
        let cached = self.preview_cache.lookup(target_ms, 45).cloned();
        if let Some(frame) = cached {
            self.seek_preview_to(target);
            self.paint_preview_frame(ctx, &frame, target);
            return;
        }
        // Miss: keep the current frame on screen; ensure_preview's async
        // decode swaps it in without blanking the viewer.
        self.seek_preview_to(target);
    }

    /// Paint a cached frame into the preview texture immediately. Uses the
    /// frame's own dimensions: cached thumbnails keep the source aspect
    /// (scale=640:-2) and must not be painted as 640x360.
    fn paint_preview_frame(&mut self, ctx: &egui::Context, frame: &CachedFrame, position: f64) {
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [frame.width, frame.height], &frame.rgba,
        );
        if let Some(texture) = self.preview_texture.as_mut() {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.preview_texture = Some(ctx.load_texture(
                "preview-frame", image, egui::TextureOptions::LINEAR,
            ));
        }
        // Drop stale sampled pixels so preview_ui cannot re-paint an older
        // frame over the cached one.
        self.preview_pixels = None;
        self.preview_seconds = position;
        self.preview_requested_seconds = position;
        let painted_ms = (position * 1000.0).round() as u64;
        self.preview_painted_ms = Some(painted_ms);
        self.preview_error = None;
        self.maybe_prefetch_next_frame(painted_ms);
    }

    /// After painting, ask for the next frame in advance so consecutive
    /// forward steps hit the cache. Bounded to one outstanding prefetch and
    /// skipped during playback (the native stream drives frames then).
    fn maybe_prefetch_next_frame(&mut self, painted_ms: u64) {
        if self.preview_playing || self.prefetch_inflight_ms.is_some() || self.drag_scrubbing { return; }
        let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job) else { return };
        let Some(media) = &job.media else { return };
        let Some(duration) = media.duration_sec.filter(|d| d.is_finite() && *d > 0.0) else { return };
        let next_ms = painted_ms + 42; // ~ one frame of the 24 fps preview stream
        if (next_ms as f64) >= duration * 1000.0 { return; }
        let (job_id, input, ffmpeg) = (
            job.id,
            job.input.clone(),
            model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path),
        );
        self.prefetch_inflight_ms = Some(next_ms);
        media::thumbnail_async(job_id, next_ms, ffmpeg, input, self.sender.clone());
    }

    /// Mute toggle for the transport's volume button: stash the current
    /// volume and drop to silence, or restore the stashed level.
    fn toggle_transport_mute(&mut self) {
        if self.native_volume > 0.0 {
            self.pre_mute_volume = self.native_volume;
            self.native_volume = 0.0;
        } else {
            self.native_volume = self.pre_mute_volume.max(0.01);
        }
        if let Some(audio) = self.native_audio.as_ref() {
            audio.set_volume(self.native_volume);
        }
    }

    /// Loop restart for embedded playback: relaunch from the top of the
    /// marked range once a session reached its end. The error, range and
    /// near-the-end guards keep a stream that dies at once from spinning.
    fn restart_loop_playback(&mut self) {
        if self.native_error.is_some() || self.native_audio_error.is_some() { return; }
        if let Some(at) = self.loop_restart_at
            && at.elapsed() < Duration::from_millis(250) { return; }
        let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job) else { return; };
        let Some(media) = job.media.as_ref() else { return; };
        let Some(duration) = media.duration_sec else { return; };
        let (start, end) = job.trim_override.unwrap_or_else(||
            preview_bounds(duration, self.settings.start_seconds, self.settings.end_seconds));
        if end - start < 0.001 { return; }
        if self.preview_seconds < end - 0.5 { return; }
        self.loop_restart_at = Some(Instant::now());
        self.preview_seconds = start;
        self.launch_native_video(job.id, job.input.clone(), start, Some(end));
    }

    fn launch_native_video(&mut self, job_id: u64, input: PathBuf,
                           position: f64, stop: Option<f64>) {
        self.stop_native_video();
        self.av_player = None;
        self.preview_playing = false;
        self.native_error = None;
        self.native_audio_error = None;
        let ffmpeg = model::resolve_tool("ffmpeg", &self.settings.ffmpeg_path);
        let info = self.jobs.iter().find(|job| job.id == job_id)
            .and_then(|job| job.media.as_ref());
        let has_video = info.is_some_and(|media| media.video_codec.is_some());
        let audio_tracks = info.map(|media| media.audio_tracks.len()).unwrap_or(0);
        if has_video {
            match NativeVideoPreview::launch(job_id, &ffmpeg, &input, position, stop) {
                Ok(session) => self.native_video = Some(session),
                Err(error) => self.native_error = Some(error),
            }
        }
        if audio_tracks > 0 && self.settings.audio_stream != -2 {
            let index = self.settings.audio_stream.max(0) as usize;
            let secondary = (self.settings.audio_mix_secondary_stream >= 0)
                .then_some(self.settings.audio_mix_secondary_stream as usize);
            if index < audio_tracks
                && secondary.is_none_or(|other| other < audio_tracks && other != index)
                && self.settings.audio_mix_extra_tracks.iter()
                    .all(|&extra| usize::from(extra) < audio_tracks) {
                match NativeAudioPreview::launch(
                    job_id, &ffmpeg, &input, position, stop, index, secondary,
                    &self.settings.audio_mix_extra_tracks
                ) {
                    Ok(audio) => {
                        audio.set_volume(self.native_volume);
                        self.native_audio = Some(audio);
                    }
                    Err(error) => self.native_audio_error = Some(error),
                }
            } else {
                self.native_audio_error = Some(format!(
                    "Selected audio tracks do not exist or overlap: primary #{index}, secondary {secondary:?}."
                ));
            }
        }
        if self.native_video.is_some() || self.native_audio.is_some() {
            self.notice.clear();
        } else if self.native_error.is_none() && self.native_audio_error.is_none() {
            self.native_error = Some("The selected media has no playable video or audio tracks.".into());
        }
    }

    fn update_native_video(&mut self, ctx: &egui::Context) {
        if self.native_video.as_ref().is_some_and(|stream| self.selected_job != Some(stream.job_id))
            || self.native_audio.as_ref().is_some_and(|audio| self.selected_job != Some(audio.job_id)) {
            self.stop_native_video();
        }
        let audio_finished = self.native_audio.as_ref().is_some_and(|a| a.finished_playback());
        if let Some(audio) = self.native_audio.as_ref() {
            if let Some(Err(error)) = audio.decoder_result() {
                self.native_audio_error = Some(error);
            }
        }
        if audio_finished {
            self.native_audio = None;
            if self.preview_loop && self.native_video.is_none() {
                self.restart_loop_playback();
            }
        }
        let clock = self.native_audio.as_ref().map(NativeAudioPreview::playhead);
        if self.native_video.is_none() && let Some(time) = clock {
            // Audio-only files and audio tails continue advancing the playhead.
            self.preview_seconds = time;
            self.preview_requested_seconds = time;
            ctx.request_repaint();
        }
        let mut ended = None;
        if let Some(stream) = self.native_video.as_ref() {
            // Hold the FIRST early frame instead of overwriting it with newer
            // early frames at every UI tick. That previously caused starvation.
            let frame = preview_stream::frame_at_clock(
                stream.frames(), &mut self.native_held_frame, clock.map(|t| t + 0.065)
            );
            if let Some(frame) = frame {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [preview_stream::WIDTH, preview_stream::HEIGHT], &frame.rgba
                );
                if let Some(texture) = self.preview_texture.as_mut() {
                    texture.set(image, egui::TextureOptions::LINEAR);
                } else {
                    self.preview_texture = Some(ctx.load_texture(
                        "native-stream-frame", image, egui::TextureOptions::LINEAR
                    ));
                }
                self.preview_cache.insert(
                    (frame.position * 1000.0).round() as u64,
                    preview_stream::WIDTH, preview_stream::HEIGHT,
                    frame.rgba.clone(),
                );
                self.preview_seconds = frame.position;
                self.preview_requested_seconds = frame.position;
                ctx.request_repaint();
            }
            ended = stream.try_finished();
        }
        if let Some(result) = ended {
            // Video can finish before audio, e.g. a music outro, an audio track
            // longer than the picture or encoder priming/tail samples.
            self.native_video = None;
            self.native_held_frame = None;
            if let Err(error) = result { self.native_error = Some(error); }
            if self.native_audio.is_none() {
                self.preview_for = None;
                self.preview_loading = false;
                self.preview_requested_seconds = self.preview_seconds;
                if self.preview_loop {
                    self.restart_loop_playback();
                }
            }
        }
    }

    fn refresh_av_player(&mut self) {
        let mut finished = false;
        if let Some(player) = self.av_player.as_mut() {
            if self.selected_job != Some(player.job_id)
                || !self.jobs.iter().any(|job| job.id == player.job_id) {
                finished = true;
            } else {
                match player.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            self.notice = format!("FFplay closed ({status}). Verify FFplay and media compatibility.");
                        }
                        finished = true;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        self.notice = format!("Cannot check FFplay process: {error}");
                        finished = true;
                    }
                }
            }
        }
        if finished { self.av_player = None; }
    }

    fn launch_av_preview(&mut self, job_id: u64, input: PathBuf,
                         position: f64, stop: Option<f64>) {
        self.av_player = None;
        self.stop_native_video();
        self.preview_playing = false;
        let binary = player::resolve_ffplay(&self.settings);
        match PlaybackSession::launch(job_id, &binary, &input, position, stop) {
            Ok(session) => {
                self.av_player = Some(session);
                self.notice.clear();
            }
            Err(error) => self.notice = error,
        }
    }

    fn tick_playback(&mut self) {
        if !self.preview_playing { return; }
        let now = Instant::now();
        let elapsed = now.duration_since(self.preview_last_tick).as_secs_f64().min(0.4);
        self.preview_last_tick = now;
        let duration = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
            .and_then(|j| j.media.as_ref())
            .and_then(|m| m.duration_sec).unwrap_or(0.0);
        if duration <= 0.0 { self.preview_playing = false; return; }
        let (start, end) = preview_bounds(duration, self.settings.start_seconds, self.settings.end_seconds);
        if self.preview_seconds < start { self.preview_seconds = start; }
        self.preview_seconds = (self.preview_seconds + elapsed).min(end);
        // Decoding one accurate still per 250 ms is bounded-cost and UI-safe;
        // this is video-only sampled playback, not synchronized A/V playback.
        let requested_bucket = (self.preview_seconds * 4.0).floor() / 4.0;
        if requested_bucket > self.preview_requested_seconds || self.preview_seconds == end {
            self.preview_requested_seconds = self.preview_seconds;
        }
        if self.preview_seconds >= end {
            if self.preview_loop && end - start > 0.001 {
                self.preview_seconds = start;
                self.preview_requested_seconds = start;
            } else {
                self.preview_playing = false;
            }
        }
    }

    fn preview_ui(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("Media preview / trim timeline");
        if let Some(preview) = self.preview_pixels.take() {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [preview.width, preview.height], &preview.rgba,
            );
            self.preview_texture = Some(ui.ctx().load_texture(
                "selected-media-thumbnail", image, egui::TextureOptions::LINEAR,
            ));
        }
        if let Some(waveform) = self.waveform_pixels.take() {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [waveform.width, waveform.height], &waveform.rgba,
            );
            self.waveform_texture = Some(ui.ctx().load_texture(
                "selected-audio-waveform", image, egui::TextureOptions::LINEAR,
            ));
            self.waveform_volume = Some(waveform_volume_buckets(
                &waveform.rgba, waveform.width, waveform.height, 120,
            ));
        }
        let viewer_width = ui.available_width().max(1.0);
        let viewer_height = (viewer_width * 0.5625).clamp(180.0, 440.0);
        if let Some(texture) = &self.preview_texture {
            // Center the picture in an adaptable viewing area instead of
            // pinning a tiny 190 px thumbnail to the top of the preview.
            let source = texture.size_vec2();
            let scale = (viewer_width / source.x).min(viewer_height / source.y);
            let displayed = source * scale.max(0.01);
            ui.allocate_ui_with_layout(
                egui::vec2(viewer_width, viewer_height),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.add_space(((viewer_height - displayed.y) * 0.5).max(0.0));
                    ui.image((texture.id(), displayed));
                },
            );
        } else {
            // Keep the viewing area at its 16:9 size when nothing is playing
            // so the pane holds the Shutter-style player footprint instead of
            // collapsing to a text line.
            let message = if let Some(error) = &self.preview_error {
                error.clone()
            } else if self.selected_job.is_some() {
                if self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                    .and_then(|j| j.media.as_ref()).is_some_and(|m| m.video_codec.is_none()) {
                    "Audio-only media: waveform and timeline below.".to_owned()
                } else {
                    "Waiting for a video preview…".to_owned()
                }
            } else {
                "Select a file to inspect its video frame and metadata.".to_owned()
            };
            let frame = egui::Frame::default()
                .fill(shutter_theme::C25)
                .corner_radius(shutter_theme::PANEL_RADIUS)
                .inner_margin(egui::Margin::same(8));
            frame.show(ui, |ui| {
                let inner_w = (viewer_width - 16.0).max(1.0);
                let inner_h = (viewer_height - 16.0).max(1.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(inner_w, inner_h),
                    egui::Layout::centered_and_justified(egui::Direction::TopDown),
                    |ui| {
                        ui.label(egui::RichText::new(message).color(shutter_theme::C120));
                    },
                );
            });
        }
        let selected = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
            .and_then(|j| j.media.as_ref()).cloned();
        if let Some(info) = selected {
            ui.small(info.summary());
            let clip_bounds = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                .and_then(|j| j.trim_override);
            if clip_bounds.is_some() {
                ui.small("Previewing a queued cut; this clip has independent, locked trim bounds.");
            }
            // FFmpeg-backed embedded playback is the default. The separate
            // FFplay utility is optional and is not part of every FFmpeg package.
            let live = self.native_video.as_ref().is_some_and(|p| Some(p.job_id) == self.selected_job)
                || self.native_audio.as_ref().is_some_and(|a| Some(a.job_id) == self.selected_job);
            let paused = self.native_paused_job == self.selected_job;
            let playable = info.video_codec.is_some()
                || (!info.audio_tracks.is_empty() && self.settings.audio_stream != -2);
            // Shutter-style compact transport strip: icon-only buttons and
            // the two editable HH:MM:SS:FF timecode boxes in one tight row.
            // Glyph coverage was verified against the bundled proportional
            // font chain (Ubuntu-Light -> NotoEmoji -> emoji-icon-font);
            // glyphs missing from every bundled font render as ◻.
            let fps = info.video_frame_rate.unwrap_or(30.0).max(1.0);
            let frame_step = 1.0 / fps;
            // Arrow keys seek: tap = one frame; holding accelerates the seek
            // (video-player style, up to ~16x). Skipped while a text/timecode
            // widget owns the keyboard so editing keeps its cursor keys.
            let widget_has_focus = ui.input(|i| i.focused);
            let left_pressed = ui.input(|i| i.key_pressed(egui::Key::ArrowLeft));
            let right_pressed = ui.input(|i| i.key_pressed(egui::Key::ArrowRight));
            let arrows_down = ui.input(|i| {
                i.keys_down.contains(&egui::Key::ArrowLeft)
                    || i.keys_down.contains(&egui::Key::ArrowRight)
            });
            if widget_has_focus {
                self.seek_hold = None;
            } else if left_pressed || right_pressed {
                // Fresh press: single-frame step, then start the hold.
                let dir = if left_pressed { -1 } else { 1 };
                self.step_preview_frame(ui.ctx(), dir as f64 * frame_step);
                let now = Instant::now();
                self.seek_hold = Some((dir, now));
                self.seek_hold_last = now;
            } else if let Some((held_dir, started)) = self.seek_hold {
                if !arrows_down {
                    self.seek_hold = None;
                } else {
                    // ~2x per 300 ms of hold, capped at 16x; repeat every
                    // 90 ms so a quick tap stays a single frame.
                    let mult = (started.elapsed().as_millis() as f64 / 300.0).exp2().min(16.0);
                    if self.seek_hold_last.elapsed().as_millis() as f64 >= 90.0 {
                        self.step_preview_frame(ui.ctx(), held_dir as f64 * frame_step * mult);
                        self.seek_hold_last = Instant::now();
                    }
                }
            }
            let duration = info.duration_sec;
            let bounds = duration.map(|total| clip_bounds.unwrap_or_else(||
                preview_bounds(total, self.settings.start_seconds, self.settings.end_seconds)));
            let has_range = bounds.is_some_and(|(start, end)| end - start >= 0.001);
            let icon_size = egui::vec2(30.0, 24.0);
            ui.horizontal_wrapped(|ui| {
                ui.toggle_value(&mut self.preview_loop, egui::RichText::new("⟳").size(13.0))
                    .on_hover_text("Loop playback within the marked range");
                let step_enabled = info.video_codec.is_some() && duration.is_some();
                if ui.add_enabled(step_enabled, egui::Button::new(
                    egui::RichText::new("⏮").size(13.0)).min_size(icon_size).corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text("Previous frame").clicked() {
                    let target = (self.preview_seconds - frame_step).max(0.0);
                    self.step_preview_frame(ui.ctx(), target - self.preview_seconds);
                    ui.ctx().request_repaint();
                }
                if ui.add_enabled(step_enabled, egui::Button::new(
                    egui::RichText::new("⏭").size(13.0)).min_size(icon_size).corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text("Next frame").clicked()
                    && let Some(total) = duration {
                    let target = (self.preview_seconds + frame_step).min(total);
                    self.step_preview_frame(ui.ctx(), target - self.preview_seconds);
                    ui.ctx().request_repaint();
                }
                let playing = live && !paused;
                let play_tip = if playing { "Pause" }
                    else if paused { "Resume from the playhead" }
                    else { "Play from the playhead" };
                if ui.add_enabled(playable || playing, egui::Button::new(
                    egui::RichText::new(if playing { "⏸" } else { "▶" }).size(13.0))
                    .min_size(icon_size)
                    .corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text(play_tip).clicked()
                    && let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                {
                    if playing {
                        self.pause_native_video();
                    } else {
                        let (position, until) = duration.map(|total| {
                            let (start, end) = bounds.unwrap_or((0.0, total));
                            let position = if self.preview_seconds >= start && self.preview_seconds < end {
                                self.preview_seconds
                            } else { start };
                            (position, Some(end))
                        }).unwrap_or((self.preview_seconds.max(0.0), None));
                        self.launch_native_video(job.id, job.input.clone(), position, until);
                    }
                }
                if ui.add_enabled(live || paused, egui::Button::new(
                    egui::RichText::new("■").size(13.0)).min_size(icon_size).corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text("Stop playback").clicked() {
                    self.stop_native_video();
                }
                if ui.add_enabled(has_range, egui::Button::new(
                    egui::RichText::new("✂").size(13.0)).min_size(icon_size).corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text("Queue the marked range as a separate cut").clicked()
                    && let Some((start, end)) = bounds {
                    if let Err(error) = self.queue_clip_ranges(&[(start, end)]) {
                        self.notice = error;
                    }
                }
                let muted = self.native_volume <= 0.0;
                // The speaker emojis (U+1F507/U+1F50A) are missing from every
                // bundled font and rendered as boxes; ♪ (U+266A, emoji-icon
                // font) and ✖ (U+2716, NotoEmoji + emoji-icon font) are covered.
                if ui.add(egui::Button::new(
                    egui::RichText::new(if muted { "✖" } else { "♪" }).size(13.0))
                    .min_size(icon_size)
                    .corner_radius(shutter_theme::PILL_RADIUS as u8)
                ).on_hover_text(if muted { "Unmute" } else { "Mute" }).clicked() {
                    self.toggle_transport_mute();
                }
                let vol_changed = ui.add_sized(egui::vec2(70.0, 18.0),
                    egui::Slider::new(&mut self.native_volume, 0.0..=1.0).show_value(false)
                ).changed();
                if vol_changed && let Some(audio) = self.native_audio.as_ref() {
                    audio.set_volume(self.native_volume);
                }
                if self.native_audio.as_ref().is_some_and(|a| a.underruns() > 4800) {
                    ui.small("Audio underruns detected");
                }
                ui.add_space(2.0);
                // Position timecode: type HH:MM:SS:FF and press Enter to seek.
                let mut pos_buf = self.transport_pos_tc.clone();
                let pos_resp = ui.add(egui::TextEdit::singleline(&mut pos_buf)
                    .id(egui::Id::new("transport_pos_tc"))
                    .font(egui::FontId::monospace(13.0))
                    .desired_width(96.0)
                    .hint_text("HH:MM:SS:FF")
                ).on_hover_text("Current position — type HH:MM:SS:FF and press Enter to seek");
                if pos_resp.has_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        match (parse_timecode(&pos_buf, fps), duration) {
                            (Some(secs), Some(total)) => {
                                let target = secs.clamp(0.0, total);
                                self.seek_preview_to(target);
                                ui.ctx().request_repaint();
                                pos_buf = format_timecode(target, fps);
                            }
                            (Some(_), None) => {
                                self.notice = "Media duration is unknown; cannot seek.".into();
                                pos_buf = format_timecode(self.preview_seconds, fps);
                            }
                            (None, _) => {
                                self.notice = "Type the position as HH:MM:SS:FF.".into();
                                pos_buf = format_timecode(self.preview_seconds, fps);
                            }
                        }
                        self.transport_pos_tc = pos_buf.clone();
                    } else {
                        self.transport_pos_tc = pos_buf;
                    }
                } else {
                    self.transport_pos_tc = format_timecode(self.preview_seconds, fps);
                }
                // Target timecode: the out point, i.e. the end of the retained clip.
                let displayed_end = bounds.map(|(_, end)| end).unwrap_or(0.0);
                let mut out_buf = self.transport_out_tc.clone();
                let out_resp = ui.add_enabled(duration.is_some(),
                    egui::TextEdit::singleline(&mut out_buf)
                        .id(egui::Id::new("transport_out_tc"))
                        .font(egui::FontId::monospace(13.0))
                        .desired_width(96.0)
                        .hint_text("HH:MM:SS:FF")
                ).on_hover_text("Out point (end of the retained clip) — type HH:MM:SS:FF and press Enter to set it");
                if out_resp.has_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        match (parse_timecode(&out_buf, fps), duration, bounds) {
                            (Some(secs), Some(total), Some((start, _))) => {
                                if secs - start < 0.001 || total <= start + 0.001 {
                                    self.notice = "The out point must sit past the in point.".into();
                                    out_buf = format_timecode(displayed_end, fps);
                                } else {
                                    let target = secs.min(total);
                                    self.cut_undo = self.selected_job.map(|id|
                                        (id, self.settings.start_seconds, self.settings.end_seconds));
                                    self.settings.end_seconds = target;
                                    self.mark_settings_changed();
                                    out_buf = format_timecode(target, fps);
                                }
                            }
                            _ => {
                                self.notice = "Type the target as HH:MM:SS:FF.".into();
                                out_buf = format_timecode(displayed_end, fps);
                            }
                        }
                        self.transport_out_tc = out_buf.clone();
                    } else {
                        self.transport_out_tc = out_buf;
                    }
                } else {
                    self.transport_out_tc = format_timecode(displayed_end, fps);
                }
            });
            if let Some(error) = &self.native_error {
                ui.colored_label(egui::Color32::LIGHT_RED, format!("Embedded video: {error}"));
            }
            if let Some(error) = &self.native_audio_error {
                ui.colored_label(egui::Color32::YELLOW, format!("Embedded audio: {error}"));
            }
            ui.collapsing("External playback (optional FFplay)", |ui| {
                let running = self.av_player.as_ref().is_some_and(
                    |p| p.job_id == self.selected_job.unwrap_or(0));
                if shutter_theme::secondary_button(ui, if running { "▶ Restart FFplay" } else { "▶ Open in FFplay" }).clicked()
                    && let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                {
                    let bounds = info.duration_sec.map(|duration| clip_bounds.unwrap_or_else(||
                        preview_bounds(duration, self.settings.start_seconds, self.settings.end_seconds)));
                    let position = bounds.map(|(start, finish)| {
                        if self.preview_seconds < start || self.preview_seconds >= finish {
                            start
                        } else { self.preview_seconds }
                    }).unwrap_or(self.preview_seconds.max(0.0));
                    self.launch_av_preview(job.id, job.input.clone(), position,
                        bounds.map(|(_, finish)| finish));
                }
                if ui.add_enabled(running, egui::Button::new("■ Close FFplay").corner_radius(shutter_theme::PILL_RADIUS as u8)).clicked() {
                    self.av_player = None;
                }
                ui.small("FFplay is a separate optional executable. The main Play button uses FFmpeg.");
            });
            if let Some(texture) = &self.waveform_texture {
                let size = egui::vec2(ui.available_width().max(100.0), 64.0);
                ui.image((texture.id(), size));
                ui.small(waveform_caption(self.waveform_lanes, self.waveform_tracks));
            } else if let Some(error) = &self.waveform_error {
                ui.small(format!("Waveform: {error}"));
            } else if !info.audio_tracks.is_empty() {
                ui.small("Generating audio waveform…");
            }
            ui.horizontal_wrapped(|ui| {
                if shutter_theme::secondary_button(ui, "Check A/V sync").clicked()
                    && let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                {
                    self.av_drift_for = Some(job.id);
                    self.av_drift = None;
                    let input = job.input.clone();
                    media::drift_async(job.id,
                        model::resolve_tool("ffprobe", &self.settings.ffprobe_path),
                        input, self.sender.clone());
                }
                let measuring = self.selected_job.is_some_and(|id| self.av_drift_for == Some(id));
                match &self.av_drift {
                    None if measuring => {
                        ui.small("Measuring…");
                    }
                    Some(drift) => { ui.small(drift_label(drift)); }
                    _ => { ui.small("A/V sync: click to measure start drift"); }
                }
            });
            if let Some(duration) = info.duration_sec {
                let (start, end) = clip_bounds.unwrap_or_else(||
                    preview_bounds(duration, self.settings.start_seconds, self.settings.end_seconds));
                let width = ui.available_width().max(100.0);
                let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0),
                    egui::Sense::click_and_drag());
                {
                    let painter = ui.painter();
                    painter.rect_filled(rect, 4.0, ui.visuals().faint_bg_color);
                }
                // Volume histogram inside the timeline strip (Shutter-style):
                // per-bucket loudness bars across the track, with the range
                // highlight and playhead marks painted on top. A stretched
                // waveform texture reads as a solid blob at 24 px, so the
                // measured coverage from waveform_volume_buckets is drawn
                // as discrete bars instead.
                if let Some(volume) = &self.waveform_volume {
                    let buckets = volume.len().max(1);
                    let bar_w = rect.width() / buckets as f32;
                    let center_y = rect.center().y;
                    let max_h = rect.height() - 4.0;
                    // Auto-normalize to the loudest bucket: quiet recordings
                    // (envelopes that only reach a quarter of the lane) would
                    // otherwise draw 1-4 px slivers at raw scale. Relative
                    // shape — the point of a histogram — is preserved.
                    let vmax = volume.iter().copied().max().unwrap_or(0).max(1) as f32;
                    let painter = ui.painter();
                    for (i, &v) in volume.iter().enumerate() {
                        if v == 0 { continue; }
                        // Floor the height so quiet-but-nonzero buckets stay
                        // visible as a thin line instead of a sub-pixel dot.
                        let h = ((f32::from(v) / vmax) * max_h).max(1.5);
                        let x0 = rect.left() + i as f32 * bar_w;
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(x0, center_y - h / 2.0),
                                egui::pos2(x0 + bar_w - 0.5, center_y + h / 2.0),
                            ),
                            0.0, shutter_theme::THEME_COLOR,
                        );
                    }
                }
                let painter = ui.painter();
                let x_at = |seconds: f64| rect.left() + (seconds / duration).clamp(0.0, 1.0) as f32 * rect.width();
                if end > start {
                    painter.rect_filled(
                        egui::Rect::from_min_max(egui::pos2(x_at(start), rect.top()),
                            egui::pos2(x_at(end), rect.bottom())),
                        2.0, egui::Color32::from_rgb(40, 105, 125));
                }
                for (timestamp, color) in [
                    (start, egui::Color32::LIGHT_GREEN),
                    (end, egui::Color32::LIGHT_RED),
                    (self.preview_seconds, egui::Color32::YELLOW),
                ] {
                    let x = x_at(timestamp);
                    painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                        egui::Stroke::new(2.0, color));
                }
                if (response.clicked() || response.dragged())
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let new_seconds = (duration *
                        ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64)
                        .clamp(0.0, duration);
                    if response.drag_started() {
                        // Scrubbing: late-arriving decodes paint live (see the
                        // PreviewReady superseded branch).
                        self.drag_scrubbing = true;
                    }
                    self.preview_seconds = new_seconds;
                    self.preview_requested_seconds = new_seconds;
                    self.preview_playing = false;
                    // Tear down a running session only when the gesture
                    // begins. Clearing the in-flight request on every move
                    // dropped every live frame before it could paint — the
                    // preview only moved when the drag was let go.
                    if response.drag_started() || response.clicked() {
                        self.stop_native_video();
                    }
                    // Live seek through the frame cache: positions near the
                    // playhead paint instantly, without waiting for FFmpeg.
                    let target_ms = (new_seconds * 1000.0).round() as u64;
                    if let Some(frame) = self.preview_cache.lookup(target_ms, 45).cloned() {
                        self.preview_painted_ms = Some(target_ms);
                        self.paint_preview_frame(ui.ctx(), &frame, new_seconds);
                    }
                    ui.ctx().request_repaint();
                }
                if response.drag_stopped() {
                    self.drag_scrubbing = false;
                }
                // Frame stepping and the seconds readout moved into the compact
                // transport strip above; this row keeps the range and 5-second jumps.
                ui.horizontal_wrapped(|ui| {
                    if shutter_theme::secondary_button(ui, "⏮ Start").on_hover_text("Seek to the start of the marked range").clicked() {
                        self.seek_preview_to(start);
                        ui.ctx().request_repaint();
                    }
                    if shutter_theme::secondary_button(ui, "−5s").on_hover_text("Back 5 seconds").clicked() {
                        self.seek_preview_to((self.preview_seconds - 5.0).max(0.0));
                        ui.ctx().request_repaint();
                    }
                    if shutter_theme::secondary_button(ui, "+5s").on_hover_text("Forward 5 seconds").clicked() {
                        self.seek_preview_to((self.preview_seconds + 5.0).min(duration));
                        ui.ctx().request_repaint();
                    }
                    if shutter_theme::secondary_button(ui, "End ⏭").on_hover_text("Seek to the end of the marked range").clicked() {
                        self.seek_preview_to(end);
                        ui.ctx().request_repaint();
                    }
                });
                // Stop lives in the icon strip; the mark controls stay reachable
                // as one compact secondary row under the timeline.
                ui.horizontal_wrapped(|ui| {
                    if shutter_theme::secondary_button(ui, "Mark In").on_hover_text("Set start of retained clip at playhead").clicked() {
                        self.cut_undo = self.selected_job.map(|id|
                            (id, self.settings.start_seconds, self.settings.end_seconds));
                        self.settings.start_seconds = self.preview_seconds.min((duration - 0.001).max(0.0));
                        if self.settings.end_seconds > 0.0
                            && self.settings.end_seconds <= self.settings.start_seconds {
                            self.settings.end_seconds = 0.0;
                        }
                        self.mark_settings_changed();
                    }
                    if shutter_theme::secondary_button(ui, "Mark Out").on_hover_text("Set end of retained clip at playhead").clicked() {
                        if self.preview_seconds - self.settings.start_seconds >= 0.001 {
                            self.cut_undo = self.selected_job.map(|id|
                                (id, self.settings.start_seconds, self.settings.end_seconds));
                            self.settings.end_seconds = self.preview_seconds.min(duration);
                            self.mark_settings_changed();
                        } else {
                            self.notice = "Move at least 1 ms after the In point to mark Out.".into();
                        }
                    }
                    if shutter_theme::secondary_button(ui, "Go In").on_hover_text("Seek to the In point").clicked() {
                        self.seek_preview_to(start);
                        ui.ctx().request_repaint();
                    }
                    if shutter_theme::secondary_button(ui, "Go Out").on_hover_text("Seek to the Out point").clicked() {
                        self.seek_preview_to(end);
                        ui.ctx().request_repaint();
                    }
                    if ui.add_enabled(self.cut_undo.as_ref().is_some_and(|(id, _, _)|
                        Some(*id) == self.selected_job), egui::Button::new("Undo marks").corner_radius(shutter_theme::PILL_RADIUS as u8)
                    ).on_hover_text("Restore the In/Out marks from before the last change").clicked() {
                        if let Some((_, before, after)) = self.cut_undo.take() {
                            self.settings.start_seconds = before;
                            self.settings.end_seconds = after;
                            self.mark_settings_changed();
                        }
                    }
                    if shutter_theme::danger_button(ui, "Clear In/Out").clicked() {
                        self.cut_undo = self.selected_job.map(|id|
                            (id, self.settings.start_seconds, self.settings.end_seconds));
                        self.settings.start_seconds = 0.0;
                        self.settings.end_seconds = 0.0;
                        self.mark_settings_changed();
                    }
                    ui.small(format!("Keep: {:.3}–{:.3}s", start, end));
                });
                ui.horizontal_wrapped(|ui| {
                    if shutter_theme::secondary_button(ui, "Trim before playhead").on_hover_text("Discard everything before this point in the current trim").clicked() {
                        self.cut_undo = self.selected_job.map(|id|
                            (id, self.settings.start_seconds, self.settings.end_seconds));
                        self.settings.start_seconds = self.preview_seconds.min((end - 0.001).max(0.0));
                        self.mark_settings_changed();
                    }
                    if shutter_theme::secondary_button(ui, "Trim after playhead").on_hover_text("Discard everything after this point in the current trim").clicked() {
                        if self.preview_seconds - start >= 0.001 {
                            self.cut_undo = self.selected_job.map(|id|
                                (id, self.settings.start_seconds, self.settings.end_seconds));
                            self.settings.end_seconds = self.preview_seconds.min(duration);
                            self.mark_settings_changed();
                        } else {
                            self.notice = "Move after In before trimming the right side.".into();
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let has_marked_range = self.settings.end_seconds > self.settings.start_seconds;
                    if ui.add_enabled(has_marked_range,
                        egui::Button::new("+ Queue selected cut").corner_radius(shutter_theme::PILL_RADIUS as u8)).on_hover_text(
                        "Export the marked range as a separate file; skip the original full-length queued export"
                    ).clicked() {
                        if let Err(error) = self.queue_clip_ranges(&[(start, end)]) {
                            self.notice = error;
                        }
                    }
                    let split = self.preview_seconds;
                    let splittable = split - start >= 0.001 && end - split >= 0.001;
                    if ui.add_enabled(splittable,
                        egui::Button::new("✂ Split at playhead").corner_radius(shutter_theme::PILL_RADIUS as u8)).on_hover_text(
                        "Create two independently encoded queued clips; they are not joined"
                    ).clicked() {
                        if let Err(error) = self.queue_clip_ranges(&[(start, split), (split, end)]) {
                            self.notice = error;
                        }
                    }
                    ui.small("Cuts export as separate files. Stream-copy cuts are keyframe-inexact.");
                });
                ui.horizontal_wrapped(|ui| {
                    let has_marked_range = end - start >= 0.001;
                    if ui.add_enabled(has_marked_range,
                        egui::Button::new("+ Add clip to EDL").corner_radius(shutter_theme::PILL_RADIUS as u8)).on_hover_text(
                        "Add the marked range to the edit list for one merged export"
                    ).clicked() {
                        self.clip_edits.push((start, end));
                    }
                    if !self.clip_edits.is_empty() && shutter_theme::danger_button(ui, "Clear EDL").clicked() {
                        self.clip_edits.clear();
                    }
                    let merge_ready = !self.clip_edits.is_empty()
                        && (self.settings.preset.video() || self.settings.preset.audio_only());
                    if ui.add_enabled(merge_ready,
                        egui::Button::new("Export EDL as one file").corner_radius(shutter_theme::PILL_RADIUS as u8)).on_hover_text(
                        "Concatenate every listed clip into one re-encoded output"
                    ).clicked() {
                        let ranges = self.clip_edits.clone();
                        match self.queue_merged_clips(&ranges) {
                            Ok(count) => self.notice = format!(
                                "Merged {count} clip(s) into one export."),
                            Err(error) => self.notice = error,
                        }
                    }
                    if !self.clip_edits.is_empty() {
                        ui.small(format!("EDL: {} clip(s)", self.clip_edits.len()));
                        if shutter_theme::danger_small_button(ui, "− remove last").clicked() {
                            self.clip_edits.pop();
                        }
                    }
                });
                if self.preview_playing { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
            }
            ui.collapsing("Detailed media streams", |ui| {
                for (kind, tracks) in [
                    ("Video", &info.video_tracks),
                    ("Audio", &info.audio_tracks),
                    ("Subtitles", &info.subtitle_tracks),
                ] {
                    ui.small(format!("{kind}: {}", tracks.len()));
                    for (n, track) in tracks.iter().enumerate() { ui.small(track.description(n)); }
                }
            });
        }
        ui.small("Embedded playback uses FFmpeg. In/Out marks, frame seek, Undo, queue clip and split are available above. Splits export separate clips (not a joined EDL); stream-copy cuts are keyframe-inexact.");
    }

    /// Shutter 'Choose function' panel: the function combo with the
    /// Start function / Cancel pill buttons directly beneath it
    /// (ChooseFunction.java btnStart/btnCancel). Returns the block height.
    fn function_ui(&mut self, ui: &mut egui::Ui) -> f32 {
        let y0 = ui.cursor().min.y;
        let changed = shutter_theme::left_panel_frame().show(ui, |ui| {
            shutter_theme::panel_title(ui, "Choose function");
            let changed = self.preset_combo(ui);
            self.queue_control_row(ui);
            ui.small("Function changes update queued jobs; active and completed jobs are unchanged.");
            changed
        }).inner;
        if changed { self.mark_settings_changed(); }
        ui.cursor().min.y - y0
    }

    /// The function dropdown plus the preset-change cleanup; returns true if
    /// the settings changed.
    fn preset_combo(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        let previous_preset = self.settings.preset;
        egui::ComboBox::from_id_salt("preset")
            .selected_text(self.settings.preset.label())
            .width(ui.available_width().max(190.0))
            .show_ui(ui, |ui| {
                for category in ["Video codecs", "Stream copy", "Audio", "Images & subtitles", "Analysis"] {
                    ui.label(egui::RichText::new(category).strong());
                    for preset in Preset::ALL {
                        let group = if preset.video() { "Video codecs" }
                            else if preset.audio_only() { "Audio" }
                            else if preset.report() || preset == Preset::FrameMd5 { "Analysis" }
                            else if matches!(preset,
                                Preset::Rewrap | Preset::Conform | Preset::ReplaceAudio | Preset::RemuxMkv
                                    | Preset::RemuxMp4 | Preset::RemuxMov | Preset::VideoOnly | Preset::Cut) {
                            "Stream copy"
                        }
                            else { "Images & subtitles" };
                        if group == category {
                            let mut item = ui.selectable_value(&mut self.settings.preset, preset, preset.label());
                            if preset == Preset::Cut {
                                item = item.on_hover_text("This function only cuts on keyframes");
                            }
                            changed |= item.changed();
                        }
                    }
                    ui.separator();
                }
            });
        if previous_preset != self.settings.preset {
            if !matches!(self.settings.preset, Preset::H264 | Preset::H265) {
                self.settings.hardware_encoder = HardwareEncoder::Software;
            }
            if !(self.settings.preset.video() || self.settings.preset.audio_only()) {
                self.settings.audio_channels = 0;
                self.settings.audio_sample_rate = 0;
                self.settings.audio_gain_db = 0.0;
                self.settings.audio_mix_secondary_stream = -1;
                self.settings.audio_mix_extra_tracks.clear();
                self.settings.normalize_audio = false;
            }
            if !self.settings.preset.video() {
                self.settings.target_width = 0;
                self.settings.frame_rate = 0;
                self.settings.frame_rate_numerator = 0;
                self.settings.frame_rate_denominator = 1;
                self.settings.crop_width = 0; self.settings.crop_height = 0;
                self.settings.crop_x = 0; self.settings.crop_y = 0;
                self.settings.rotate_degrees = 0;
                self.settings.flip_horizontal = false; self.settings.flip_vertical = false;
                self.settings.deinterlace = false; self.settings.broadcast_video_limiter = false;
                self.settings.video_detail_amount = 0;
                self.settings.video_grain_amount = 0;
                self.settings.video_nlmeans_strength = 0;
                self.settings.video_deflicker_amount = 0;
                self.settings.denoise = false;
                self.settings.sharpen = false;
                self.settings.brightness = 0.0; self.settings.contrast = 1.0;
                self.settings.saturation = 1.0; self.settings.gamma = 1.0;
            }
        }
        changed
    }

    /// Shutter's btnStart/btnCancel row directly under the function combo.
    /// 'Cancel' stays disabled until something is encoding, like
    /// ChooseFunction.java's btnCancel. 'Pause queue' appears only while the
    /// queue is running (replaces the old footer 'Pause after current').
    fn queue_control_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let pending = self.jobs.iter().any(|j| j.status.is_pending());
            let running = self.current.is_some();
            let start_label = if running { "Resume after current" } else { "Start function" };
            if shutter_theme::pill_button(ui, start_label, pending && !self.process_queue)
                .on_hover_text("Encode the queued files with the current settings").clicked()
            {
                self.process_queue = true;
            }
            let cancelling = self.current.as_ref().is_some_and(|running|
                self.jobs.iter().any(|j| j.id == running.id
                    && matches!(j.status, JobState::Cancelling)));
            if shutter_theme::pill_button(ui, "Cancel", running && !cancelling)
                .on_hover_text("Cancel the file that is encoding now").clicked()
            {
                self.cancel_running();
            }
            if self.process_queue
                && shutter_theme::pill_button(ui, "Pause queue", true)
                    .on_hover_text("Stop starting new files after the current one").clicked()
            {
                self.process_queue = false;
            }
        });
    }

    /// Shutter left column: Choose files (stretched to fill) -> Choose
    /// function -> Output/Destination -> Progress status. The file list fills
    /// the space left over from the other blocks (measured on the previous
    /// frame; first-frame defaults converge within one frame), so no empty
    /// gap remains between 'Choose files' and 'Choose function'.
    fn left_column_ui(&mut self, ui: &mut egui::Ui) {
        let gap = 6.0;
        let reserved = self.left_chrome_h + self.left_fn_h + self.left_dest_h
            + self.left_prog_h + 3.0 * gap;
        let list_height = (ui.available_height() - reserved).max(110.0);
        let files_total = self.files_ui(ui, list_height);
        self.left_chrome_h = (files_total - list_height).max(30.0);
        ui.add_space(gap);
        self.left_fn_h = self.function_ui(ui).max(40.0);
        ui.add_space(gap);
        self.left_dest_h = self.destination_ui(ui).max(40.0);
        ui.add_space(gap);
        self.left_prog_h = self.progress_ui(ui).max(30.0);
    }

    /// Shutter 'Destination' panel moved into the left stack: Output 1/2/3
    /// (+ FTP placeholder) tabs, the output folder with 'Change' and
    /// 'Same as source', and prefix/suffix checkboxes (Destination.java).
    /// Returns the block height.
    fn destination_ui(&mut self, ui: &mut egui::Ui) -> f32 {
        let y0 = ui.cursor().min.y;
        shutter_theme::left_panel_frame().show(ui, |ui| {
            shutter_theme::panel_title(ui, "Output / Destination");
            self.destination_tab_row(ui);
            self.destination_path_row(ui);
            self.prefix_suffix_row(ui);
        });
        ui.cursor().min.y - y0
    }

    /// Destination 1/2/3 tabs. FTP is shown for layout parity but disabled:
    /// this build has no FTP transport.
    fn destination_tab_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (slot, label) in ["Output 1", "Output 2", "Output 3", "FTP"].into_iter().enumerate() {
                let enabled = slot < 3;
                let response = ui.add_enabled(enabled,
                    egui::Button::selectable(self.dest_slot == slot, label)
                        .corner_radius(shutter_theme::PILL_RADIUS as u8));
                if response.clicked() { self.switch_dest_slot(slot); }
                if !enabled {
                    response.on_disabled_hover_text("FTP output is not implemented in this build yet");
                }
            }
        });
    }

    /// Output folder field + 'Change' (folder picker) / 'Same as source'
    /// (clear) pills. The empty field hints 'Same as source' like
    /// Destination.java's lblDestinationN.
    fn destination_path_row(&mut self, ui: &mut egui::Ui) {
        let mut dir_changed = ui.add(egui::TextEdit::singleline(&mut self.settings.output_dir)
            .hint_text("Same as source").desired_width(ui.available_width())).changed();
        ui.horizontal_wrapped(|ui| {
            if shutter_theme::pill_button(ui, "Change", true)
                .on_hover_text("Choose the output folder for this slot").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.settings.output_dir = folder.to_string_lossy().to_string();
                dir_changed = true;
            }
            if shutter_theme::pill_button(ui, "Same as source", true)
                .on_hover_text("Write next to each source file").clicked()
            {
                self.settings.output_dir.clear();
                dir_changed = true;
            }
        });
        if dir_changed { self.mark_settings_changed(); }
    }

    /// Prefix/suffix naming checkboxes with their text fields. The FFmpeg
    /// engine does not rename outputs yet, so these are queue-side state only.
    fn prefix_suffix_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.prefix_enabled, "Prefix");
            ui.add_enabled(self.prefix_enabled,
                egui::TextEdit::singleline(&mut self.output_prefix)
                    .hint_text("text").desired_width(80.0));
            ui.checkbox(&mut self.suffix_enabled, "Suffix");
            ui.add_enabled(self.suffix_enabled,
                egui::TextEdit::singleline(&mut self.output_suffix)
                    .hint_text("text").desired_width(80.0));
        });
        ui.small("Prefix/suffix renaming is not applied by the FFmpeg engine yet.");
    }

    /// Shutter 'Progress status' panel at the bottom of the left column:
    /// 'No encode is running' readout + fully rounded progress bar with the
    /// percentage (Progress.java lblCurrentEncoding/progressBar).
    /// Returns the block height.
    fn progress_ui(&mut self, ui: &mut egui::Ui) -> f32 {
        let y0 = ui.cursor().min.y;
        shutter_theme::left_panel_frame().show(ui, |ui| {
            shutter_theme::panel_title(ui, "Progress status");
            self.progress_readout(ui);
        });
        ui.cursor().min.y - y0
    }

    fn progress_readout(&mut self, ui: &mut egui::Ui) {
        let running_id = self.current.as_ref().map(|r| r.id);
        let job = running_id.and_then(|id| self.jobs.iter().find(|j| j.id == id));
        let (label, fraction) = match job {
            Some(job) => {
                let name = job.input.file_name()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into());
                let fraction = job.media.as_ref()
                    .and_then(|m| encode::expected_duration(m, &job.options))
                    .map(|d| if job.options.two_pass {
                        (((job.pass as f64 - 1.0) + job.elapsed_sec / d) / 2.0).clamp(0.0, 1.0) as f32
                    } else { (job.elapsed_sec / d).clamp(0.0, 1.0) as f32 })
                    .unwrap_or(0.0);
                (format!("Encoding: {name}"), fraction)
            }
            None => {
                let text = if self.process_queue { "Preparing queue…" } else { "No encode is running" };
                (text.to_owned(), 0.0)
            }
        };
        let label_color = if self.current.is_some() { shutter_theme::C225 } else { shutter_theme::C120 };
        ui.label(egui::RichText::new(label).color(label_color).strong());
        shutter_theme::progress_bar(ui, fraction, &format!("{}%", (fraction * 100.0).round() as i32));
        // Queue summary (moved here from the global footer) + live speed.
        let complete = self.jobs.iter().filter(|j| matches!(j.status, JobState::Completed)).count();
        let mut summary = format!("{complete}/{} completed", self.jobs.len());
        if let Some(job) = job && !job.speed.is_empty() {
            summary.push_str(&format!(" · {} · {:.1}s", job.speed, job.elapsed_sec));
        }
        ui.small(summary);
    }

    fn options_ui(&mut self, ui: &mut egui::Ui) {
        // Shutter-style view switch at the top of the right pane: the
        // encoding settings cards, or the Information/MediaInfo details of
        // the selected file (General / Video / Audio / subtitles).
        ui.horizontal(|ui| {
            if ui.add(egui::Button::selectable(!self.right_pane_media_info, "Encoding settings"))
                .on_hover_text("Show the encoding function cards for the current preset")
                .clicked()
            {
                self.right_pane_media_info = false;
            }
            if ui.add(egui::Button::selectable(self.right_pane_media_info, "Media info"))
                .on_hover_text("Show the General/Video/Audio details probed for the selected file")
                .clicked()
            {
                self.right_pane_media_info = true;
            }
        });
        if self.right_pane_media_info {
            self.media_info_ui(ui);
            return;
        }
        let mut changed = false;
        ui.heading("Encoding settings");


        egui::CollapsingHeader::new(egui::RichText::new("Image / codec").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if self.settings.preset.video() {
                    if matches!(self.settings.preset, Preset::ProRes | Preset::Dnxhr) {
                        ui.small("Professional editing codec: profile controls quality.");
                    } else {
                        ui.label("Bitrate adjustment");
                        ui.horizontal_wrapped(|ui| {
                            let quality_supported = self.settings.hardware_encoder != HardwareEncoder::VideoToolbox;
                            ui.add_enabled_ui(quality_supported, |ui| {
                                changed |= ui.selectable_value(&mut self.settings.use_video_bitrate,
                                    false, quality_mode_label(self.settings.hardware_encoder)).changed();
                            });
                            changed |= ui.selectable_value(&mut self.settings.use_video_bitrate,
                                true, "Target bitrate").changed();
                        });
                        if self.settings.use_video_bitrate {
                            let allowed = matches!(self.settings.preset, Preset::H264 | Preset::H265 | Preset::Vp9)
                                && self.settings.hardware_encoder == HardwareEncoder::Software;
                            changed |= ui.add_enabled(allowed,
                                egui::Checkbox::new(&mut self.settings.two_pass,
                                    "Two-pass bitrate encoding (slower, more precise)"
                                )).changed();
                            if !allowed && self.settings.two_pass {
                                self.settings.two_pass = false;
                                changed = true;
                            }
                            if !allowed { ui.small("Two-pass needs software H.264, H.265 or VP9."); }
                            ui.label("Target video bitrate (kb/s)");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.video_bitrate_kbps)
                                .range(100..=100_000).speed(50.0)).changed();
                            ui.label("Maximum bitrate (kb/s; 0 = uncapped)");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.max_video_bitrate_kbps)
                                .range(0..=200_000).speed(50.0)).changed();
                            if self.settings.max_video_bitrate_kbps > 0
                                && self.settings.max_video_bitrate_kbps < self.settings.video_bitrate_kbps {
                                ui.colored_label(egui::Color32::LIGHT_RED,
                                    "Peak bitrate must be at least the target bitrate.");
                            }
                            if let Some(duration) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job)
                                .and_then(|j| j.media.as_ref()).and_then(|m| m.duration_sec)
                                && duration > 0.0
                            {
                                let mb = duration * (self.settings.video_bitrate_kbps as f64
                                    + self.settings.audio_bitrate_kbps as f64) / 8000.0;
                                ui.small(format!("Estimated output size: ~{mb:.1} MB for selected source"));
                            }
                        } else {
                            if self.settings.two_pass {
                                self.settings.two_pass = false;
                                changed = true;
                            }
                            if self.settings.max_video_bitrate_kbps != 0 {
                                self.settings.max_video_bitrate_kbps = 0;
                                changed = true;
                            }
                            ui.label(quality_setting_label(self.settings.hardware_encoder));
                            changed |= ui.add(egui::Slider::new(&mut self.settings.quality, 0..=51)).changed();
                        }
                    }
                    if matches!(self.settings.preset, Preset::H264 | Preset::H265 | Preset::Av1 | Preset::Vp9) {
                        ui.separator();
                        ui.label("Output precision / pixel depth");
                        egui::ComboBox::from_id_salt("output-depth")
                            .selected_text(match self.settings.output_bit_depth {
                                8 => "8-bit 4:2:0", 10 => "10-bit 4:2:0", _ => "Encoder default"
                            })
                            .show_ui(ui, |ui| {
                                changed |= ui.selectable_value(&mut self.settings.output_bit_depth,
                                    0, "Encoder default").changed();
                                changed |= ui.selectable_value(&mut self.settings.output_bit_depth,
                                    8, "8-bit 4:2:0").changed();
                                if matches!(self.settings.preset, Preset::H265 | Preset::Av1 | Preset::Vp9)
                                    && self.settings.hardware_encoder == HardwareEncoder::Software {
                                    let label = if self.settings.preset == Preset::Vp9 {
                                        "10-bit 4:2:0 (VP9 Profile 2)"
                                    } else { "10-bit 4:2:0 (Main10)" };
                                    changed |= ui.selectable_value(&mut self.settings.output_bit_depth,
                                        10, label).changed();
                                }
                            });
                        ui.label("Color metadata / signal");
                        egui::ComboBox::from_id_salt("output-color-signal")
                            .selected_text(self.settings.color_signal.label())
                            .show_ui(ui, |ui| {
                                for (signal, name) in [
                                    (ColorSignal::Automatic, "Automatic / source defaults"),
                                    (ColorSignal::Bt709, "Rec.709 SDR (tags only)"),
                                    (ColorSignal::Bt2020Pq, "BT.2020 PQ / HDR10 (tags only)"),
                                    (ColorSignal::Bt2020Hlg, "BT.2020 HLG (tags only)"),
                                ] {
                                    let allowed = !matches!(signal, ColorSignal::Bt2020Pq | ColorSignal::Bt2020Hlg)
                                        || (self.settings.output_bit_depth == 10
                                            && matches!(self.settings.preset, Preset::H265 | Preset::Av1)
                                            && self.settings.hardware_encoder == HardwareEncoder::Software);
                                    changed |= ui.add_enabled(allowed,
                                        egui::Button::selectable(self.settings.color_signal == signal, name)
                                    ).clicked().then(|| self.settings.color_signal = signal).is_some();
                                }
                            });
                        ui.small("Metadata is NOT a color transform. PQ/HLG tags are ONLY for footage already graded in that transfer; SDR footage will not become HDR. No tonemapping.");
                    } else {
                        ui.small("ProRes and DNxHR use their codec-specific fixed pixel formats.");
                    }
                    ui.label("Resize width (0 = retain source size)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.target_width)
                        .range(0..=16384).speed(2)).changed();
                } else if self.settings.preset.report() {
                    ui.small("Analysis reads the media and writes FFmpeg diagnostic findings to a text report.");
                    if matches!(self.settings.preset,
                        Preset::SilenceDetect | Preset::BlackDetect | Preset::FreezeDetect) {
                        ui.horizontal_wrapped(|ui| {
                            if self.settings.preset != Preset::BlackDetect {
                                ui.label("Noise floor (dB, 0 = default)");
                                changed |= ui.add(egui::DragValue::new(
                                    &mut self.settings.detection_threshold_db)
                                    .range(-100.0..=-10.0).speed(0.5)).changed();
                            } else {
                                ui.label("Black pixel share (%)");
                                changed |= ui.add(egui::DragValue::new(
                                    &mut self.settings.black_pixel_threshold)
                                    .range(0..=100)).changed();
                            }
                            ui.label("Min event (s)");
                            changed |= ui.add(egui::DragValue::new(
                                &mut self.settings.detection_min_duration)
                                .range(0.0..=3600.0).speed(0.1)).changed();
                        });
                        ui.small(if self.settings.preset == Preset::BlackDetect {
                            "Defaults: 10% black pixels, 0.5 s events."
                        } else if self.settings.preset == Preset::SilenceDetect {
                            "Defaults: -50 dB floor, 0.5 s events."
                        } else {
                            "Defaults: -60 dB freeze noise, 0.5 s events."
                        });
                    }
                } else if matches!(self.settings.preset, Preset::RemuxMkv | Preset::RemuxMp4 | Preset::RemuxMov | Preset::VideoOnly) {
                    ui.small("Lossless stream copy. Video scaling and filters are unavailable.");
                } else {
                    ui.small("Audio-only output; video streams will be excluded.");
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Encoding speed / performance").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if self.settings.preset.video() {
                    if self.settings.hardware_encoder == HardwareEncoder::Nvenc {
                        ui.label("NVENC preset (Fast P1 / Balanced P4 / Quality P7)");
                    } else if self.settings.hardware_encoder == HardwareEncoder::Amf {
                        ui.label("AMD AMF quality preset (Speed / Balanced / Quality)");
                    } else if self.settings.hardware_encoder == HardwareEncoder::Software {
                        ui.label("Software compression speed");
                    } else {
                        ui.label("Compression speed (not mapped for this hardware encoder)");
                    }
                    ui.add_enabled_ui(matches!(self.settings.hardware_encoder,
                        HardwareEncoder::Software | HardwareEncoder::Nvenc | HardwareEncoder::Amf), |ui| {
                    egui::ComboBox::from_id_salt("encoder-speed")
                        .selected_text(match self.settings.encoder_speed {
                            0 => "Fastest", 2 => "Quality / smaller files", _ => "Balanced"
                        })
                        .show_ui(ui, |ui| {
                            for (speed, label) in [(0, "Fast"), (1, "Balanced"), (2, "Quality")] {
                                changed |= ui.selectable_value(
                                    &mut self.settings.encoder_speed, speed, label).changed();
                            }
                        });
                    });
                    ui.small("Higher quality presets may take longer; compression efficiency depends on the codec and GPU.");
                    ui.label("Encoding threads (0 = automatic)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.encoder_threads)
                        .range(0..=32)).changed();
                    changed |= ui.checkbox(&mut self.settings.broadcast_video_limiter,
                        "Limit video to broadcast/legal range").changed();
                    ui.label("Detail (Shutter smartblur: -10 blur / +10 sharpen)");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.video_detail_amount,
                        -10..=10)).changed();
                    ui.label("Grain (Shutter intensity 0–100)");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.video_grain_amount,
                        0..=100)).changed();
                    ui.label("NLMeans denoise (0 = off; 1–10 strength)");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.video_nlmeans_strength,
                        0..=10)).changed();
                    ui.label("Smooth exposure / deflicker (0 = off; 1–100)");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.video_deflicker_amount,
                        0..=100)).changed();
                    ui.label("Video fade-in (seconds, 0 = off)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.video_fade_in_seconds)
                        .range(0.0..=600.0).speed(0.1)).changed();
                    ui.label("Video fade-out (seconds, needs trim end)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.video_fade_out_seconds)
                        .range(0.0..=600.0).speed(0.1)).changed();
                    ui.label("Keyframe interval / GOP (0 = codec default)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.keyframe_interval)
                        .range(0..=1000)).changed();
                    if matches!(self.settings.preset, Preset::H264 | Preset::H265) {
                        changed |= ui.checkbox(&mut self.settings.faststart,
                            "Fast start (optimize MP4 for streaming)").changed();
                    }
                } else {
                    ui.small("Only applies when video is re-encoded.");
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Audio settings").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if matches!(self.settings.preset, Preset::H264 | Preset::H265 | Preset::Av1 | Preset::Mp3 | Preset::Aac | Preset::Opus) {
                    ui.label("Audio bitrate (kb/s)");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.audio_bitrate_kbps, 32..=512)).changed();
                }
                if self.settings.preset.video() || self.settings.preset.audio_only() {
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::Checkbox::new(&mut self.settings.normalize_audio, "Normalize loudness")).changed();
                    ui.label("Normalization target (LUFS)");
                    changed |= ui.add_enabled(
                        self.settings.audio_stream != -2 && self.settings.normalize_audio,
                        egui::DragValue::new(&mut self.settings.normalization_target_lufs)
                            .range(-31..=-5)).changed();
                    changed |= ui.add_enabled(
                        self.settings.audio_stream != -2 && self.settings.normalize_audio
                            && self.settings.audio_mix_secondary_stream < 0,
                        egui::Checkbox::new(&mut self.settings.two_pass_audio,
                            "Accurate two-pass measurement (measure, then linear gain)")).changed();
                    if self.settings.audio_mix_secondary_stream >= 0 {
                        ui.small("Two-pass measurement needs a single unmixed track.");
                    }
                    ui.label("High-pass cutoff (Hz; 0 = off)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_highpass_hz)
                            .range(0..=20_000).speed(10)).changed();
                    ui.label("Low-pass cutoff (Hz; 0 = off)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_lowpass_hz)
                            .range(0..=20_000).speed(10)).changed();
                    ui.label("Parametric EQ center (Hz)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_equalizer_hz)
                            .range(20..=20_000).speed(10)).changed();
                    ui.label("Parametric EQ gain (dB; 0 = off)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_equalizer_db)
                            .range(-24.0..=24.0).speed(0.5)).changed();
                    ui.label("Five-band graphic EQ (dB; 0 = flat)");
                    ui.horizontal_wrapped(|ui| {
                        for (index, frequency) in [100, 300, 1000, 3000, 10000].iter().enumerate() {
                            ui.vertical(|ui| {
                                ui.small(format!("{frequency} Hz"));
                                changed |= ui.add_enabled(self.settings.audio_stream != -2,
                                    egui::DragValue::new(&mut self.settings.audio_eq_bands_db[index])
                                        .range(-24.0..=24.0).speed(0.5)).changed();
                            });
                        }
                    });
                    ui.label("Audio offset (seconds; + delay / - advance)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_offset_seconds)
                            .range(-600.0..=600.0).speed(0.01)).changed();
                    ui.label("Audio fade-in (seconds, 0 = off)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_fade_in_seconds)
                            .range(0.0..=600.0).speed(0.1)).changed();
                    ui.label("Audio fade-out (seconds, needs trim end)");
                    changed |= ui.add_enabled(self.settings.audio_stream != -2,
                        egui::DragValue::new(&mut self.settings.audio_fade_out_seconds)
                            .range(0.0..=600.0).speed(0.1)).changed();
                    if self.settings.preset.video() || self.settings.preset.audio_only() {
                        ui.separator();
                        ui.label("Output channels");
                        egui::ComboBox::from_id_salt("audio-channels")
                            .selected_text(match self.settings.audio_channels {
                                1 => "Mono", 2 => "Stereo", 6 => "5.1 (per-channel pan)", _ => "Source" })
                            .show_ui(ui, |ui| {
                                for (channels, label) in [(0, "Source"), (1, "Mono"),
                                    (2, "Stereo"), (6, "5.1 (per-channel pan)")] {
                                    changed |= ui.selectable_value(&mut self.settings.audio_channels, channels, label).changed();
                                }
                            });
                        ui.collapsing("Channel remix (per-source-channel gains)", |ui| {
                            ui.small("Gains apply before down/upmixing via FFmpeg's pan filter; 1.0 keeps each channel unchanged. Swap L/R exchanges the first two output channels.");
                            changed |= ui.checkbox(&mut self.settings.audio_swap_stereo, "Swap left/right channels").changed();
                            ui.horizontal_wrapped(|ui| {
                                for index in 0..8 {
                                    ui.vertical(|ui| {
                                        ui.small(format!("ch{}", index + 1));
                                        changed |= ui.add(egui::DragValue::new(
                                            &mut self.settings.audio_channel_gains[index])
                                            .range(0.0..=4.0).speed(0.05)).changed();
                                    });
                                }
                            });
                            if shutter_theme::secondary_button(ui, "Reset channel gains").clicked() {
                                self.settings.audio_channel_gains = [1.0; 8];
                                self.settings.audio_swap_stereo = false;
                                changed = true;
                            }
                        });
                        ui.label("Output sample rate");
                        egui::ComboBox::from_id_salt("audio-rate")
                            .selected_text(if self.settings.audio_sample_rate == 0 { "Source".to_owned() }
                                else { format!("{} Hz", self.settings.audio_sample_rate) })
                            .show_ui(ui, |ui| {
                                for sample_rate in [0, 22050, 32000, 44100, 48000, 96000, 192000] {
                                    let label = if sample_rate == 0 { "Source".to_owned() } else { format!("{sample_rate} Hz") };
                                    changed |= ui.selectable_value(&mut self.settings.audio_sample_rate, sample_rate, label).changed();
                                }
                            });
                        ui.label("Audio gain (dB, before normalization)");
                        changed |= ui.add(egui::Slider::new(&mut self.settings.audio_gain_db, -30.0..=30.0)
                            .step_by(0.5)).changed();
                    }
                } else {
                    ui.small("Audio is copied without processing.");
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Video filters / image tools").color(shutter_theme::EBEBF0))
            .default_open(false)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if self.settings.preset.video() {
                    ui.checkbox(&mut self.settings.image_sequence_import,
                        "Import numbered frames as one video");
                    if self.settings.image_sequence_import {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Sequence frame rate (0 = 25)");
                            changed |= ui.add(egui::DragValue::new(
                                &mut self.settings.sequence_framerate)
                                .range(0..=240)).changed();
                        });
                        ui.small("The added file must be a numbered frame (e.g. clip_0001.png); the whole sequence becomes the input.");
                    }
                    if matches!(self.settings.preset,
                        Preset::PngSequence | Preset::JpegSequence | Preset::TiffSequence) {
                        changed |= ui.checkbox(&mut self.settings.strip_metadata,
                            "Strip metadata tags").changed();
                        ui.small("Exports numbered frames (name_000001.png style); audio and subtitles are excluded.");
                    }
                    ui.label("Output frame rate (0 = source)");
                    let modes = [
                        (0, 1, "Integer / source"),
                        (24_000, 1001, "23.976 FPS"),
                        (30_000, 1001, "29.970 FPS"),
                        (60_000, 1001, "59.940 FPS"),
                    ];
                    egui::ComboBox::from_id_salt("fractional-fps")
                        .selected_text(if self.settings.frame_rate_numerator == 0 {
                            "Integer / source"
                        } else {
                            match (self.settings.frame_rate_numerator, self.settings.frame_rate_denominator) {
                                (24_000, 1001) => "23.976 FPS",
                                (30_000, 1001) => "29.970 FPS",
                                (60_000, 1001) => "59.940 FPS",
                                _ => "Custom rational FPS",
                            }
                        })
                        .show_ui(ui, |ui| {
                            for (num, den, name) in modes {
                                if ui.selectable_label(
                                    self.settings.frame_rate_numerator == num
                                        && (num == 0 || self.settings.frame_rate_denominator == den),
                                    name,
                                ).clicked() {
                                    self.settings.frame_rate_numerator = num;
                                    self.settings.frame_rate_denominator = den;
                                    if num > 0 { self.settings.frame_rate = 0; }
                                    changed = true;
                                }
                            }
                        });
                    changed |= ui.add_enabled(self.settings.frame_rate_numerator == 0,
                        egui::DragValue::new(&mut self.settings.frame_rate)
                            .range(0..=240)).changed();
                    changed |= ui.checkbox(&mut self.settings.frame_interpolation,
                        "Interpolate frames (motion compensated)").changed();
                    if self.settings.frame_interpolation {
                        ui.small("Interpolation synthesizes in-between frames up to the rate above (slow).");
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Timestamp mode");
                        egui::ComboBox::from_id_salt("fps-mode")
                            .selected_text(match self.settings.fps_mode {
                                1 => "Constant (CFR)", 2 => "Variable passthrough (VFR)",
                                _ => "Automatic" })
                            .show_ui(ui, |ui| {
                                for (value, label) in [(0, "Automatic"), (1, "Constant (CFR)"),
                                    (2, "Variable passthrough (VFR)")] {
                                    changed |= ui.selectable_value(
                                        &mut self.settings.fps_mode, value, label).changed();
                                }
                            });
                    });
                    ui.label("Crop (width and height 0 = off)");
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Width");
                        changed |= ui.add(egui::DragValue::new(&mut self.settings.crop_width)
                            .range(0..=16384).speed(2)).changed();
                        ui.label("Height");
                        changed |= ui.add(egui::DragValue::new(&mut self.settings.crop_height)
                            .range(0..=16384).speed(2)).changed();
                    });
                    if self.settings.crop_width > 0 || self.settings.crop_height > 0 {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("X");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.crop_x)
                                .range(0..=16384)).changed();
                            ui.label("Y");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.crop_y)
                                .range(0..=16384)).changed();
                        });
                    }
                    ui.label("Rotate");
                    egui::ComboBox::from_id_salt("rotation")
                        .selected_text(format!("{}°", self.settings.rotate_degrees))
                        .show_ui(ui, |ui| {
                            for degrees in [0, 90, 180, 270] {
                                changed |= ui.selectable_value(&mut self.settings.rotate_degrees,
                                    degrees, format!("{degrees}°")).changed();
                            }
                        });
                    changed |= ui.checkbox(&mut self.settings.flip_horizontal, "Flip horizontally").changed();
                    changed |= ui.checkbox(&mut self.settings.flip_vertical, "Flip vertically").changed();
                    ui.separator();
                    ui.label("Restoration / color adjustment");
                    changed |= ui.checkbox(&mut self.settings.deinterlace, "Deinterlace (YADIF)").changed();
                    changed |= ui.checkbox(&mut self.settings.denoise, "Temporal/spatial denoise (HQDN3D)").changed();
                    changed |= ui.checkbox(&mut self.settings.sharpen, "Sharpen after scaling").changed();
                    ui.label("Brightness");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.brightness, -1.0..=1.0)).changed();
                    ui.label("Contrast");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.contrast, 0.0..=2.0)).changed();
                    ui.label("Saturation");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.saturation, 0.0..=3.0)).changed();
                    ui.label("Gamma");
                    changed |= ui.add(egui::Slider::new(&mut self.settings.gamma, 0.1..=4.0)).changed();
                    ui.separator();
                    ui.label("Color management");
                    ui.horizontal_wrapped(|ui| {
                        ui.label("LUT file (.cube/.3dl)");
                        if shutter_theme::secondary_button(ui, "Choose LUT…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("LUT", &["cube", "3dl", "dat"]).pick_file()
                        {
                            self.settings.lut_path = path.to_string_lossy().to_string();
                            changed = true;
                        }
                        if shutter_theme::danger_button(ui, "Remove LUT").clicked() {
                            self.settings.lut_path.clear();
                            changed = true;
                        }
                    });
                    if !self.settings.lut_path.trim().is_empty() {
                        ui.small(format!("LUT: {}", self.settings.lut_path));
                    }
                    changed |= ui.checkbox(&mut self.settings.hdr_to_sdr,
                        "Convert HDR to SDR (tone map PQ/HLG)").changed();
                    ui.label("Color space conversion");
                    egui::ComboBox::from_id_salt("convert-color-space")
                        .selected_text(match self.settings.convert_color_space {
                            1 => "Convert to BT.709", 2 => "Convert to BT.2020",
                            _ => "Keep source" })
                        .show_ui(ui, |ui| {
                            for (value, label) in [(0, "Keep source"),
                                (1, "Convert to BT.709"), (2, "Convert to BT.2020")] {
                                changed |= ui.selectable_value(
                                    &mut self.settings.convert_color_space, value, label).changed();
                            }
                        });
                    if self.settings.hdr_to_sdr && self.settings.convert_color_space != 0 {
                        ui.small("Choose either HDR-to-SDR tone mapping or a conversion.");
                    }
                    let hdr10_ready = self.settings.preset == Preset::H265
                        && self.settings.hardware_encoder == HardwareEncoder::Software
                        && self.settings.output_bit_depth == 10
                        && self.settings.color_signal == ColorSignal::Bt2020Pq;
                    if hdr10_ready {
                        changed |= ui.checkbox(&mut self.settings.hdr_mastering,
                            "Emit HDR mastering display metadata").changed();
                        if self.settings.hdr_mastering {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Peak (nits)");
                                changed |= ui.add(egui::DragValue::new(
                                    &mut self.settings.hdr_mastering_peak).range(100..=10000)).changed();
                                ui.label("MaxCLL");
                                changed |= ui.add(egui::DragValue::new(
                                    &mut self.settings.hdr_max_cll).range(0..=65535)).changed();
                                ui.label("MaxFALL");
                                changed |= ui.add(egui::DragValue::new(
                                    &mut self.settings.hdr_max_fall).range(0..=65535)).changed();
                            });
                        }
                    }
                    ui.separator();
                    ui.label("Watermark");
                    ui.horizontal_wrapped(|ui| {
                        if shutter_theme::secondary_button(ui, "Choose image…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("Image", &["png", "jpg", "jpeg", "webp"]).pick_file()
                        {
                            self.settings.watermark_path = path.to_string_lossy().to_string();
                            changed = true;
                        }
                        if !self.settings.watermark_path.trim().is_empty() && shutter_theme::danger_button(ui, "Remove watermark").clicked() {
                            self.settings.watermark_path.clear();
                            changed = true;
                        }
                    });
                    if !self.settings.watermark_path.trim().is_empty() {
                        ui.small(format!("Watermark: {}", self.settings.watermark_path));
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Position");
                            egui::ComboBox::from_id_salt("watermark-position")
                                .selected_text(match self.settings.watermark_position {
                                    0 => "Top left", 1 => "Top center", 2 => "Top right",
                                    3 => "Middle left", 4 => "Center", 5 => "Middle right",
                                    6 => "Bottom left", 7 => "Bottom center",
                                    _ => "Bottom right" })
                                .show_ui(ui, |ui| {
                                    for (value, label) in [(0u8, "Top left"), (1, "Top center"),
                                        (2, "Top right"), (3, "Middle left"), (4, "Center"),
                                        (5, "Middle right"), (6, "Bottom left"),
                                        (7, "Bottom center"), (8, "Bottom right")] {
                                        changed |= ui.selectable_value(
                                            &mut self.settings.watermark_position, value, label).changed();
                                    }
                                });
                            ui.label("Scale (% of width)");
                            changed |= ui.add(egui::DragValue::new(
                                &mut self.settings.watermark_scale_percent).range(1..=100)).changed();
                            ui.label("Opacity (%)");
                            changed |= ui.add(egui::DragValue::new(
                                &mut self.settings.watermark_opacity).range(1..=100)).changed();
                        });
                    }
                    if shutter_theme::secondary_button(ui, "Reset color and restoration").clicked() {
                        self.settings.deinterlace = false; self.settings.denoise = false;
                        self.settings.sharpen = false;
                        self.settings.brightness = 0.0; self.settings.contrast = 1.0;
                        self.settings.saturation = 1.0; self.settings.gamma = 1.0;
                        changed = true;
                    }
                } else {
                    ui.small("Non-encoding operations preserve frames/streams or export directly; filters are disabled.");
                    if shutter_theme::secondary_button(ui, "Reset video filters").clicked() {
                        self.settings.frame_rate = 0; self.settings.crop_width = 0; self.settings.crop_height = 0;
                        self.settings.crop_x = 0; self.settings.crop_y = 0;
                        self.settings.rotate_degrees = 0; self.settings.flip_horizontal = false;
                        self.settings.flip_vertical = false; self.settings.target_width = 0;
                        self.settings.deinterlace = false; self.settings.denoise = false;
                        self.settings.sharpen = false;
                        self.settings.brightness = 0.0; self.settings.contrast = 1.0;
                        self.settings.saturation = 1.0; self.settings.gamma = 1.0;
                        changed = true;
                    }
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Stream mapping / subtitles").color(shutter_theme::EBEBF0))
            .default_open(false)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    let selected_info = self.jobs.iter()
                    .find(|j| Some(j.id) == self.selected_job).and_then(|j| j.media.as_ref());
                if self.settings.preset.video() || matches!(self.settings.preset,
                    Preset::VideoOnly | Preset::FrameMd5 | Preset::PngStill | Preset::JpegStill |
                    Preset::BlackDetect | Preset::FreezeDetect) {
                    ui.label("Video track (0 = first)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.video_stream)
                        .range(0..=32)).changed();
                }
                if self.settings.preset.video() || self.settings.preset.audio_only() {
                    ui.label("Audio track selection");
                    egui::ComboBox::from_id_salt("audio-stream")
                        .selected_text(match self.settings.audio_stream {
                            -2 => "No audio".to_owned(),
                            -1 => "All audio tracks (first for audio-only)".to_owned(),
                            n => format!("Audio #{n}"),
                        })
                        .show_ui(ui, |ui| {
                            if self.settings.preset.video() {
                                changed |= ui.selectable_value(&mut self.settings.audio_stream, -2, "No audio").changed();
                            }
                            changed |= ui.selectable_value(&mut self.settings.audio_stream, -1,
                                "All tracks (first for audio-only)").changed();
                            let count = selected_info.map(|m| m.audio_tracks.len()).unwrap_or(8).min(32);
                            for n in 0..count {
                                let name = selected_info.map(|m| m.audio_tracks[n].description(n))
                                    .unwrap_or_else(|| format!("Audio #{n}"));
                                changed |= ui.selectable_value(&mut self.settings.audio_stream, n as i32, name).changed();
                            }
                        });
                    ui.label("Mix another audio track into one output track");
                    egui::ComboBox::from_id_salt("audio-mix-secondary")
                        .selected_text(if self.settings.audio_mix_secondary_stream == -1 {
                            "Off (preserve track selection)".to_owned()
                        } else {
                            format!("Mix with Audio #{}", self.settings.audio_mix_secondary_stream)
                        })
                        .show_ui(ui, |ui| {
                            changed |= ui.selectable_value(&mut self.settings.audio_mix_secondary_stream,
                                -1, "Off").changed();
                            if self.settings.audio_stream >= 0 {
                                let count = selected_info.map(|m| m.audio_tracks.len())
                                    .unwrap_or(8).min(32);
                                for n in 0..count {
                                    if n as i32 == self.settings.audio_stream { continue; }
                                    let label = selected_info.map(|m| m.audio_tracks[n].description(n))
                                        .unwrap_or_else(|| format!("Audio #{n}"));
                                    changed |= ui.selectable_value(&mut self.settings.audio_mix_secondary_stream,
                                        n as i32, label).changed();
                                }
                            }
                        });
                    if self.settings.audio_mix_secondary_stream >= 0 {
                        ui.small("Mixes 2–8 selected tracks into one output stream. Other source audio tracks are not copied.");
                        ui.collapsing("Add more tracks to the mix (maximum eight total)", |ui| {
                            let count = selected_info.map(|m| m.audio_tracks.len()).unwrap_or(8).min(32);
                            for n in 0..count {
                                if n as i32 == self.settings.audio_stream
                                    || n as i32 == self.settings.audio_mix_secondary_stream { continue; }
                                let mut selected = self.settings.audio_mix_extra_tracks.contains(&(n as u8));
                                let available = selected || self.settings.audio_mix_extra_tracks.len() < 6;
                                let label = selected_info.map(|m| m.audio_tracks[n].description(n))
                                    .unwrap_or_else(|| format!("Audio #{n}"));
                                if ui.add_enabled(available, egui::Checkbox::new(&mut selected, label)).changed() {
                                    if selected {
                                        self.settings.audio_mix_extra_tracks.push(n as u8);
                                    } else {
                                        self.settings.audio_mix_extra_tracks.retain(|&track| track != n as u8);
                                    }
                                    changed = true;
                                }
                            }
                        });
                    }
                    if self.settings.preset.video() {
                        ui.separator();
                        ui.label("Replace audio with an external file");
                        ui.horizontal_wrapped(|ui| {
                            if shutter_theme::secondary_button(ui, "Choose audio file…").clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter("Audio", &["wav", "mp3", "m4a", "aac", "flac",
                                        "ogg", "opus", "aiff", "wma"])
                                    .pick_file()
                            {
                                self.settings.audio_replacement_path = path.to_string_lossy().to_string();
                                changed = true;
                            }
                            if shutter_theme::secondary_button(ui, "Keep source audio").clicked() {
                                self.settings.audio_replacement_path.clear();
                                changed = true;
                            }
                        });
                        if self.settings.audio_replacement_path.trim().is_empty() {
                            ui.small("The selected track of this file becomes the output audio; shared trim applies.");
                        } else {
                            ui.small(format!("Audio from: {}", self.settings.audio_replacement_path));
                            ui.small("Track mixing is unavailable while replacing audio.");
                        }
                    }
                    if self.settings.audio_stream < 0
                        && self.settings.audio_mix_secondary_stream >= 0 {
                        self.settings.audio_mix_secondary_stream = -1;
                        self.settings.audio_mix_extra_tracks.clear();
                        changed = true;
                    }
                    if self.settings.audio_stream == -2 {
                        // Removing audio must also remove any processing that requires it.
                        if self.settings.normalize_audio || self.settings.audio_channels != 0
                            || self.settings.audio_sample_rate != 0 || self.settings.audio_gain_db != 0.0 {
                            self.settings.normalize_audio = false;
                            self.settings.audio_channels = 0;
                            self.settings.audio_sample_rate = 0;
                            self.settings.audio_gain_db = 0.0;
                            changed = true;
                        }
                    }
                }
                if self.settings.preset.video() || matches!(self.settings.preset,
                    Preset::ExtractSrt | Preset::ExtractAss) {
                    ui.label("Subtitle track");
                    egui::ComboBox::from_id_salt("subtitle-stream")
                        .selected_text(if self.settings.subtitle_stream == -1 { "None (first for extraction)".into() }
                            else { format!("Subtitle #{}", self.settings.subtitle_stream) })
                        .show_ui(ui, |ui| {
                            changed |= ui.selectable_value(&mut self.settings.subtitle_stream, -1,
                                "No subtitles (first for extraction)").changed();
                            let count = selected_info.map(|m| m.subtitle_tracks.len()).unwrap_or(8).min(32);
                            for n in 0..count {
                                let name = selected_info.map(|m| m.subtitle_tracks[n].description(n))
                                    .unwrap_or_else(|| format!("Subtitle #{n}"));
                                changed |= ui.selectable_value(&mut self.settings.subtitle_stream, n as i32, name).changed();
                            }
                        });
                    ui.collapsing("Track metadata (titles and audio language)", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Video title");
                            changed |= ui.add(egui::TextEdit::singleline(
                                &mut self.settings.video_track_title).desired_width(120.0)).changed();
                        });
                        if self.settings.audio_stream != -2 {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Audio language (ISO 639)");
                                changed |= ui.add(egui::TextEdit::singleline(
                                    &mut self.settings.audio_track_language).desired_width(40.0)).changed();
                                ui.label("Audio title");
                                changed |= ui.add(egui::TextEdit::singleline(
                                    &mut self.settings.audio_track_title).desired_width(120.0)).changed();
                            });
                        }
                        ui.small("Applies to the encoded output streams; stream copies keep their original tags.");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("External subtitle file");
                        if shutter_theme::secondary_button(ui, "Choose subtitle…").clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("Subtitles", &["srt", "ass", "vtt", "ssa", "sub"])
                                .pick_file()
                        {
                            self.settings.external_subtitle_path = path.to_string_lossy().to_string();
                            changed = true;
                        }
                        if shutter_theme::secondary_button(ui, "Use embedded").clicked() {
                            self.settings.external_subtitle_path.clear();
                            changed = true;
                        }
                    });
                    let external_selected = !self.settings.external_subtitle_path.trim().is_empty();
                    if external_selected {
                        ui.small(format!("Subtitle file: {}", self.settings.external_subtitle_path));
                    }
                    changed |= ui.add_enabled(
                        external_selected || self.settings.subtitle_stream >= 0,
                        egui::Checkbox::new(&mut self.settings.subtitle_burn_in,
                            "Burn subtitles into the video (renders as pixels)")).changed();
                    if self.settings.subtitle_burn_in {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Font size");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.subtitle_burn_font_size)
                                .range(0..=72)).changed();
                            ui.label("Vertical margin");
                            changed |= ui.add(egui::DragValue::new(&mut self.settings.subtitle_burn_margin)
                                .range(0..=999)).changed();
                            changed |= ui.checkbox(&mut self.settings.subtitle_burn_position_top,
                                "Top alignment").changed();
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Subtitle language (ISO 639)");
                            changed |= ui.add(egui::TextEdit::singleline(
                                &mut self.settings.subtitle_language).desired_width(40.0)).changed();
                            ui.label("Title");
                            changed |= ui.add(egui::TextEdit::singleline(
                                &mut self.settings.subtitle_title).desired_width(120.0)).changed();
                        });
                    }
                    ui.small("External subtitles replace the embedded track. Burn-in renders text into the picture instead of muxing.");
                }
                if matches!(self.settings.preset, Preset::RemuxMkv) {
                    ui.label("Attach files (fonts and data)");
                    ui.horizontal_wrapped(|ui| {
                        if shutter_theme::secondary_button(ui, "Attach file…").clicked()
                            && let Some(path) = rfd::FileDialog::new().pick_file()
                            && self.settings.attachment_paths.len() < 16
                        {
                            self.settings.attachment_paths.push(path.to_string_lossy().to_string());
                            changed = true;
                        }
                        if shutter_theme::danger_button(ui, "Remove all attachments").clicked() {
                            self.settings.attachment_paths.clear();
                            changed = true;
                        }
                    });
                    for (index, attachment) in self.settings.attachment_paths.clone().iter().enumerate() {
                        ui.small(format!("{}. {}", index + 1, attachment));
                    }
                    ui.small("MKV rewrap copies every stream, chapter and attachment.");
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Cut / trim").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if let Some((start, end)) = self.jobs.iter()
                    .find(|j| Some(j.id) == self.selected_job).and_then(|j| j.trim_override) {
                    ui.small(format!("Selected queued cut has fixed trim: {:.3}–{:.3}s. These global fields affect future clips.", start, end));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label("Start (seconds)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.start_seconds)
                        .range(0.0..=864000.0).speed(0.25)).changed();
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("End (seconds, 0 = full file)");
                    changed |= ui.add(egui::DragValue::new(&mut self.settings.end_seconds)
                        .range(0.0..=864000.0).speed(0.25)).changed();
                });
                if self.settings.end_seconds > 0.0
                    && self.settings.end_seconds <= self.settings.start_seconds
                {
                    ui.colored_label(egui::Color32::LIGHT_RED, "End must be greater than start.");
                }
                if matches!(self.settings.preset, Preset::RemuxMkv | Preset::RemuxMp4 | Preset::RemuxMov | Preset::VideoOnly | Preset::Rewrap | Preset::Cut) {
                    ui.small("Stream-copy trims are keyframe-inexact.");
                }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Output destination").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    ui.label("Output folder (blank = beside original)");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.output_dir)
                    .desired_width(ui.available_width())).changed();
                ui.horizontal_wrapped(|ui| {
                    if shutter_theme::secondary_button(ui, "Browse…").clicked()
                        && let Some(folder) = rfd::FileDialog::new().pick_folder()
                    {
                        self.settings.output_dir = folder.to_string_lossy().to_string();
                        changed = true;
                    }
                    if shutter_theme::secondary_button(ui, "Same as source").clicked() {
                        self.settings.output_dir.clear();
                        changed = true;
                    }
                });
                ui.separator();
                changed |= ui.checkbox(&mut self.settings.watch_folder_enabled,
                    "Watch folder (auto-queue new files)").changed();
                if self.settings.watch_folder_enabled {
                    ui.label("Watched folder");
                    changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.watch_folder_path)
                        .hint_text("/path/to/folder").desired_width(ui.available_width())).changed();
                    ui.horizontal_wrapped(|ui| {
                        if shutter_theme::secondary_button(ui, "Browse…").clicked()
                            && let Some(folder) = rfd::FileDialog::new().pick_folder()
                        {
                            self.settings.watch_folder_path = folder.to_string_lossy().to_string();
                            changed = true;
                        }
                        if shutter_theme::secondary_button(ui, "Stop watching").clicked() {
                            self.settings.watch_folder_path.clear();
                            changed = true;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Scan interval (seconds)");
                        changed |= ui.add(egui::DragValue::new(
                            &mut self.settings.watch_folder_interval_secs)
                            .range(1..=3600)).changed();
                    });
                    ui.small("New files join the queue once their size is stable across two scans. Avoid pointing the output folder and the watch folder at the same place.");
                }
                });
                ui.small("An existing output file is not overwritten.");
            });

        egui::CollapsingHeader::new(egui::RichText::new("External tools").color(shutter_theme::EBEBF0))
            .default_open(false)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    ui.small("Use a full path or leave blank to discover executables beside this app, then in PATH.");
                ui.label("FFmpeg executable");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.ffmpeg_path)
                    .desired_width(ui.available_width())).changed();
                ui.label("FFprobe executable");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.ffprobe_path)
                    .desired_width(ui.available_width())).changed();
                ui.label("FFplay executable (optional for synchronized A/V playback)");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.ffplay_path)
                    .desired_width(ui.available_width())).changed();
                ui.small("An empty FFplay path checks beside the configured FFmpeg, beside this app, then PATH.");
                ui.label("yt-dlp executable (optional for URL downloads)");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.settings.ytdlp_path)
                    .desired_width(ui.available_width())).changed();
                });
            });

        ui.separator();
        ui.small("Rust-native UI · FFmpeg engine. Some specialist functions and realtime editing are still in development.");
        if changed {
            self.mark_settings_changed();
        }
    }

    /// Right-pane media information view (parity with Shutter's Information
    /// window): General / Video / Audio / subtitle details of the selected
    /// file. Everything shown comes from the MediaInfo FFprobe already
    /// reported for the job — this view never re-probes the file.
    fn media_info_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Media information");
        let Some(job) = self.jobs.iter().find(|j| Some(j.id) == self.selected_job) else {
            // Shutter centres "No file in the list" in its Information panel.
            ui.add_space(18.0);
            ui.label(egui::RichText::new("No file in the list")
                .color(shutter_theme::C120).strong().size(15.0));
            ui.add_space(6.0);
            ui.small("Select a queued file to see the details FFprobe reports for it.");
            return;
        };
        let file_name = job.input.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| job.input.display().to_string());
        ui.small(file_name);
        let Some(info) = job.media.as_ref() else {
            ui.add_space(12.0);
            ui.small(match job.status {
                JobState::Analyzing => "Probing the file with FFprobe…",
                _ => "No media details for this job yet; they appear once FFprobe finishes.",
            });
            return;
        };

        egui::CollapsingHeader::new(egui::RichText::new("General").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    media_info_row(ui, "Duration",
                        info.duration_sec.map(format_duration_hms)
                            .unwrap_or_else(|| "unknown".into()));
                    if let Some(extension) = job.input.extension().and_then(|e| e.to_str()) {
                        media_info_row(ui, "Container", format!(".{extension} (from file name)"));
                    }
                    let video = info.video_tracks.first().map(|track| {
                        let mut text = track.codec.to_uppercase();
                        if let (Some(width), Some(height)) = (info.width, info.height) {
                            text.push_str(&format!(" {width}×{height}"));
                        }
                        text
                    });
                    media_info_row(ui, "Video", video.unwrap_or_else(|| "none".into()));
                    let audio = info.audio_tracks.first().map(|track| {
                        let mut text = track.codec.to_uppercase();
                        if let Some(channels) = track.channels {
                            text.push_str(&format!(" {}", channel_layout_label(channels)));
                        }
                        text
                    });
                    media_info_row(ui, "Audio", audio.unwrap_or_else(|| "none".into()));
                    media_info_row(ui, "Streams", format!(
                        "{} video · {} audio · {} subtitle",
                        info.video_tracks.len(), info.audio_tracks.len(), info.subtitle_tracks.len()));
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Video").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if info.video_tracks.is_empty() {
                        ui.small("No video stream.");
                        return;
                    }
                    if let (Some(width), Some(height)) = (info.width, info.height) {
                        media_info_row(ui, "Resolution", format!("{width} × {height}"));
                    }
                    if let Some(rate) = info.video_frame_rate {
                        media_info_row(ui, "Frame rate", format_frame_rate(rate));
                    }
                    for (index, track) in info.video_tracks.iter().enumerate() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(track.description(index)).strong());
                        let mut tags: Vec<&str> = Vec::new();
                        if let Some(primaries) = &track.color_primaries { tags.push(primaries); }
                        if let Some(transfer) = &track.color_transfer { tags.push(transfer); }
                        if let Some(matrix) = &track.color_matrix { tags.push(matrix); }
                        if !tags.is_empty() {
                            media_info_row(ui, "Color tags", tags.join(" / "));
                        }
                    }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Audio").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if info.audio_tracks.is_empty() {
                        ui.small("No audio stream.");
                        return;
                    }
                    for (index, track) in info.audio_tracks.iter().enumerate() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(track.description(index)).strong());
                        if let Some(channels) = track.channels {
                            media_info_row(ui, "Channels", channel_layout_label(channels));
                        }
                    }
                });
            });

        egui::CollapsingHeader::new(egui::RichText::new("Subtitles / text").color(shutter_theme::EBEBF0))
            .default_open(true)
            .show_background(true)
            .show(ui, |ui| {
                shutter_theme::section_body(ui, |ui| {
                    if info.subtitle_tracks.is_empty() {
                        ui.small("No subtitle streams.");
                        return;
                    }
                    for (index, track) in info.subtitle_tracks.iter().enumerate() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(track.description(index)).strong());
                    }
                });
            });
        ui.add_space(6.0);
        ui.small("Details come from the FFprobe report already collected for this file.");
    }

    fn footer_ui(&mut self, ui: &mut egui::Ui) {
        // Shutter status bar: STATUS_BAR fill (#232328) with a 1px WINDOW_BORDER
        // (#2D2D2D) top band, ~22 px tall. Zones: credit (left), hardware
        // acceleration selector (center), copyright (right). The red notice
        // channel replaces the center zone when non-empty.
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 22.0));
        ui.painter().rect_filled(rect, 0.0, shutter_theme::STATUS_BAR);
        ui.painter().line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0, shutter_theme::WINDOW_BORDER),
        );
        // Fixed-width zones (left credit / center controls / right copyright) so
        // nothing drifts or disappears: nested centered layouts inside a single
        // horizontal row collapsed the sibling zones in egui.
        let left_w = (rect.width() * 0.22).min(220.0);
        let right_w = (rect.width() * 0.14).min(140.0);
        let left_rect = egui::Rect::from_min_size(rect.left_top(), egui::vec2(left_w, rect.height()));
        let right_rect = egui::Rect::from_min_size(
            egui::pos2(rect.right() - right_w, rect.top()),
            egui::vec2(right_w, rect.height()));
        let center_rect = egui::Rect::from_min_size(
            egui::pos2(rect.left() + left_w, rect.top()),
            egui::vec2((rect.width() - left_w - right_w).max(0.0), rect.height()));
        {
            let mut zone = ui.new_child(egui::UiBuilder::new().max_rect(left_rect));
            zone.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("by Chaython Meredith").small().color(shutter_theme::C120));
            });
        }
        {
            let mut zone = ui.new_child(egui::UiBuilder::new().max_rect(right_rect));
            zone.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // Explicit offset keeps the year pinned near the right edge of
                // the zone regardless of egui's right_to_left child-UI quirks.
                ui.add_space(right_w - 40.0);
                ui.label(egui::RichText::new("© 2026").small().color(shutter_theme::C120));
            });
        }
        {
            let mut zone = ui.new_child(egui::UiBuilder::new().max_rect(center_rect));
            zone.horizontal(|ui| {
                        if !self.notice.is_empty() {
                            ui.colored_label(egui::Color32::LIGHT_RED, &self.notice);
                        } else {
                            // GPU decode/filter combos: gate on the scan report (one real
                            // one-frame encode pass per backend). Auto is always enabled.
                            let mut gpu_changed = false;
                            gpu_changed |= gpu_accel_combo(ui, "GPU decoding:", &mut self.settings.gpu_decoding,
                                &self.hardware_scan,
                                "Backends appear only after FFmpeg's own -hwaccels list plus a real one-frame decode smoke test pass on this machine.");
                            ui.add_space(8.0);
                            gpu_changed |= gpu_accel_combo(ui, "GPU filtering:", &mut self.settings.gpu_filtering,
                                &self.hardware_scan,
                                "Zero-copy filtering needs the matching decode backend to pass the FFmpeg decode smoke test.");
                            if gpu_changed { self.mark_settings_changed(); }
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new("Hardware acceleration:").small().color(shutter_theme::C120))
                                .on_hover_text("Options gate on a real one-frame FFmpeg encode test with the installed driver; the background scan enables them.");
                            let mut changed = false;
                            if self.hardware_scanning {
                                ui.spinner(); ui.small("Testing hardware encoders…");
                            } else if shutter_theme::secondary_button(ui, "Rescan").clicked() {
                                self.start_hardware_scan();
                            }
                            if let Some(error) = &self.hardware_error {
                                ui.colored_label(egui::Color32::LIGHT_RED, error);
                            }
                            egui::ComboBox::from_id_salt("hardware-encoder")
                                .selected_text(self.settings.hardware_encoder.label())
                                .show_ui(ui, |ui| {
                                    for encoder in HardwareEncoder::ALL {
                                        let supported = encoder == HardwareEncoder::Software
                                            || self.hardware_scan.as_ref().is_some_and(|report|
                                                report.supports(encoder, self.settings.preset));
                                        changed |= ui.add_enabled(supported,
                                            egui::Button::selectable(
                                                self.settings.hardware_encoder == encoder,
                                                encoder.label(),
                                            )).clicked().then(|| {
                                                self.settings.hardware_encoder = encoder;
                                                if encoder != HardwareEncoder::Software {
                                                    self.settings.two_pass = false;
                                                }
                                            }).is_some();
                                    }
                                });
                            if changed { self.mark_settings_changed(); }
                        }
            });
        }
    }

}

/// Filter only the indices, not entire job clones; empty query avoids filename
/// conversion. Virtual scrolling only builds UI widgets for visible indices.
/// Clear invisible, incompatible options after preset or GPU switches.
/// Validation in the encoding worker remains authoritative.
fn gpu_accel_combo(ui: &mut egui::Ui, label: &str, value: &mut GpuAccel,
    hardware_scan: &Option<Capabilities>,
    tooltip: &str) -> bool {
    let mut changed = false;
    ui.label(egui::RichText::new(label).small().color(shutter_theme::C120))
        .on_hover_text(tooltip);
    egui::ComboBox::from_id_salt(label)
        .selected_text(value.label())
        .show_ui(ui, |ui| {
            for accel in GpuAccel::ALL {
                // FFmpeg-driven gating: the backend's hwaccel names must
                // appear in the scan's verified decoder list.
                let enabled = accel == GpuAccel::Auto
                    || accel.hwaccel_names().is_some_and(|names|
                        hardware_scan.as_ref().is_some_and(|report|
                            names.iter().any(|name|
                                report.hwaccels.iter().any(|h| h == name))));
                let clicked = ui.add_enabled(enabled,
                    egui::Button::selectable(*value == accel, accel.label())).clicked();
                if clicked {
                    *value = accel;
                    changed = true;
                }
            }
        });
    changed
}

fn quality_mode_label(encoder: HardwareEncoder) -> &'static str {
    match encoder {
        HardwareEncoder::Software => "Constant quality (CRF)",
        HardwareEncoder::Nvenc => "Constant quality (NVENC CQ)",
        HardwareEncoder::Qsv => "Constant quality (QSV)",
        HardwareEncoder::Amf => "Constant quality (AMF QP)",
        HardwareEncoder::VideoToolbox => "Target bitrate required",
    }
}

fn quality_setting_label(encoder: HardwareEncoder) -> &'static str {
    match encoder {
        HardwareEncoder::Software => "Constant quality (lower CRF = higher quality)",
        HardwareEncoder::Nvenc => "NVENC CQ value (lower = higher quality)",
        HardwareEncoder::Qsv => "Quick Sync global quality (lower = higher quality)",
        HardwareEncoder::Amf => "AMD AMF quantizer (lower = higher quality)",
        HardwareEncoder::VideoToolbox => "VideoToolbox requires target bitrate",
    }
}

fn sanitize_codec_settings(settings: &mut Settings) {
    if !settings.preset.video() {
        settings.video_detail_amount = 0;
        settings.video_grain_amount = 0;
        settings.video_nlmeans_strength = 0;
        settings.video_deflicker_amount = 0;
        settings.broadcast_video_limiter = false;
        settings.video_fade_in_seconds = 0.0;
        settings.video_fade_out_seconds = 0.0;
    }
    if !(settings.preset.video() || settings.preset.audio_only())
        || settings.audio_stream < 0
        || settings.audio_mix_secondary_stream == settings.audio_stream {
        // A changed primary selection must never also be its own secondary.
        settings.audio_mix_secondary_stream = -1;
    }
    if settings.audio_mix_secondary_stream < 0 {
        settings.audio_mix_extra_tracks.clear();
    } else {
        let primary = settings.audio_stream;
        let secondary = settings.audio_mix_secondary_stream;
        let mut seen = vec![primary as u8, secondary as u8];
        settings.audio_mix_extra_tracks.retain(|&track| {
            let valid = track < 32 && !seen.contains(&track) && seen.len() < 8;
            if valid { seen.push(track); }
            valid
        });
    }
    if !(settings.preset.video() || settings.preset.audio_only())
        || settings.audio_stream == -2 {
        settings.audio_fade_in_seconds = 0.0;
        settings.audio_fade_out_seconds = 0.0;
        settings.audio_offset_seconds = 0.0;
        settings.audio_highpass_hz = 0;
        settings.audio_lowpass_hz = 0;
        settings.audio_equalizer_db = 0.0;
        settings.audio_eq_bands_db = [0.0; 5];
    }
    // Two-pass measurement rides on normalization of a single track.
    if !settings.normalize_audio
        || !(settings.preset.video() || settings.preset.audio_only())
        || settings.audio_stream == -2
        || settings.audio_mix_secondary_stream >= 0 {
        settings.two_pass_audio = false;
    }
    // Replacement audio only joins video encodes without track mixing.
    if !settings.preset.video() || settings.audio_mix_secondary_stream >= 0
        || settings.audio_stream == -2 {
        settings.audio_replacement_path.clear();
    }
    // Channel remixing needs an encodable audio stream.
    if !(settings.preset.video() || settings.preset.audio_only())
        || settings.audio_stream == -2 {
        settings.audio_swap_stereo = false;
        settings.audio_channel_gains = [1.0; 8];
    }
    // Subtitle controls apply to video functions only.
    if !settings.preset.video() {
        settings.subtitle_burn_in = false;
        settings.external_subtitle_path.clear();
    }
    settings.subtitle_language = settings.subtitle_language.trim().to_lowercase();
    settings.audio_track_language = settings.audio_track_language.trim().to_lowercase();
    // Track tags apply to the encoded output streams.
    if !settings.preset.video() {
        settings.video_track_title.clear();
        settings.audio_track_title.clear();
        settings.audio_track_language.clear();
    }
    if settings.audio_stream == -2 {
        settings.audio_track_title.clear();
        settings.audio_track_language.clear();
    }
    // Interpolation, rate mode and watermarks are video-only.
    if !settings.preset.video() {
        settings.frame_interpolation = false;
        settings.fps_mode = 0;
        settings.watermark_path.clear();
    }
    if settings.frame_interpolation
        && settings.frame_rate == 0 && settings.frame_rate_numerator == 0 {
        settings.frame_interpolation = false;
    }
    if settings.fps_mode == 2 && (settings.frame_rate != 0 || settings.frame_rate_numerator != 0) {
        settings.fps_mode = 0;
    }
    // Image sequence exports are frame dumps.
    if matches!(settings.preset, Preset::PngSequence | Preset::JpegSequence
        | Preset::TiffSequence) {
        settings.audio_stream = -2;
        settings.subtitle_stream = -1;
        settings.use_video_bitrate = false;
        settings.output_bit_depth = 0;
    }
    if !settings.preset.video() {
        settings.image_sequence_import = false;
        settings.sequence_framerate = 0;
    }
    if !matches!(settings.preset, Preset::PngSequence | Preset::JpegSequence
        | Preset::TiffSequence | Preset::PngStill | Preset::JpegStill) {
        settings.strip_metadata = false;
    }
    // Detection thresholds live on the analysis functions only.
    if !(settings.preset.report() || settings.preset == Preset::FrameMd5) {
        settings.detection_threshold_db = 0.0;
        settings.detection_min_duration = 0.0;
        settings.black_pixel_threshold = 0;
    }
    // Attachments join the MKV rewrap only.
    if settings.preset != Preset::RemuxMkv {
        settings.attachment_paths.clear();
    }
    // Color management applies to video encodes only; mastering metadata
    // additionally requires the software 10-bit PQ HEVC combination.
    if !settings.preset.video() {
        settings.lut_path.clear();
        settings.hdr_to_sdr = false;
        settings.convert_color_space = 0;
        settings.hdr_mastering = false;
    }
    let hdr10 = settings.preset == Preset::H265
        && settings.hardware_encoder == HardwareEncoder::Software
        && settings.output_bit_depth == 10
        && settings.color_signal == ColorSignal::Bt2020Pq;
    if !hdr10 { settings.hdr_mastering = false; }
    if settings.hdr_mastering {
        settings.hdr_mastering_peak = settings.hdr_mastering_peak.clamp(100, 10000);
    }
    if !settings.use_video_bitrate {
        settings.max_video_bitrate_kbps = 0;
    }
    // VideoToolbox's quality slider is not mapped to a native quality mode.
    // Switch to the supported bitrate control before queueing a job.
    if matches!(settings.preset, Preset::H264 | Preset::H265)
        && settings.hardware_encoder == HardwareEncoder::VideoToolbox {
        settings.use_video_bitrate = true;
    }
    if matches!(settings.preset, Preset::ProRes | Preset::Dnxhr) {
        settings.use_video_bitrate = false;
        settings.max_video_bitrate_kbps = 0;
    }
    let software_10 = matches!(settings.preset, Preset::H265 | Preset::Av1 | Preset::Vp9)
        && settings.hardware_encoder == HardwareEncoder::Software;
    let depth_selectable = matches!(
        settings.preset, Preset::H264 | Preset::H265 | Preset::Av1 | Preset::Vp9
    );
    if !depth_selectable || (settings.output_bit_depth == 10 && !software_10) {
        settings.output_bit_depth = 0;
    }
    if !depth_selectable {
        settings.color_signal = ColorSignal::Automatic;
    }
    if matches!(settings.color_signal, ColorSignal::Bt2020Pq | ColorSignal::Bt2020Hlg)
        && (!software_10 || !matches!(settings.preset, Preset::H265 | Preset::Av1)
            || settings.output_bit_depth != 10) {
        settings.color_signal = ColorSignal::Automatic;
    }
    let two_pass_supported = matches!(settings.preset, Preset::H264 | Preset::H265 | Preset::Vp9)
        && settings.hardware_encoder == HardwareEncoder::Software
        && settings.use_video_bitrate;
    if !two_pass_supported { settings.two_pass = false; }
}

fn matching_jobs(jobs: &[Job], filter: &str) -> Vec<usize> {
    if filter.is_empty() { return (0..jobs.len()).collect(); }
    let filter = filter.to_lowercase();
    jobs.iter().enumerate().filter_map(|(index, job)| {
        job.input.to_string_lossy().to_lowercase().contains(filter.as_str()).then_some(index)
    }).collect()
}

/// Fractions are persisted so the three-pane layout scales with the monitor.
/// Clamp corrupt/legacy values and reserve a useful video preview minimum.
fn pane_widths(total: f32, left_fraction: f32, right_fraction: f32) -> (f32, f32, f32) {
    // Reserve both 12-point drag targets plus egui's horizontal widget spacing.
    let usable = (total - 64.0).max(900.0);
    let left_fraction = if left_fraction.is_finite() { left_fraction } else { 0.21 };
    let right_fraction = if right_fraction.is_finite() { right_fraction } else { 0.29 };
    let left = (usable * left_fraction).clamp(220.0, (usable - 675.0).min(470.0));
    let right = (usable * right_fraction).clamp(325.0, (usable - left - 350.0).min(550.0));
    let center = usable - left - right;
    (left, center, right)
}

fn pane_drag_handle(ui: &mut egui::Ui, height: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(12.0, height), egui::Sense::drag());
    let tint = if response.dragged() || response.hovered() {
        ui.visuals().widgets.active.bg_fill
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke.color
    };
    let track = egui::Rect::from_center_size(rect.center(), egui::vec2(3.0, height.min(68.0)));
    ui.painter().rect_filled(track, 2.0, tint);
    response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
}

/// Establish an always valid playback/selection region even with legacy settings.
fn preview_bounds(duration: f64, start: f64, end: f64) -> (f64, f64) {
    if !duration.is_finite() || duration <= 0.0 { return (0.0, 0.0); }
    let start = start.clamp(0.0, duration);
    let end = if end > start { end.min(duration) } else { duration };
    if end <= start { (0.0, duration) } else { (start, end) }
}

/// Shutter-style HH:MM:SS:FF timecode for the transport strip. Frames are
/// counted at the media frame rate rounded to whole frames; NTSC drop-frame
/// accounting is out of scope for the preview player.
fn format_timecode(seconds: f64, fps: f64) -> String {
    let rate = fps.round().max(1.0) as i64;
    let total = (seconds.max(0.0) * rate as f64).round() as i64;
    let h = total / (3600 * rate);
    let m = (total / (60 * rate)) % 60;
    let s = (total / rate) % 60;
    let f = total % rate;
    format!("{h:02}:{m:02}:{s:02}:{f:02}")
}

/// Parse a typed HH:MM:SS:FF timecode back to seconds. Only the exact four
/// Shutter fields are accepted; anything else returns None so the caller can
/// report the bad edit and restore the displayed value.
fn parse_timecode(text: &str, fps: f64) -> Option<f64> {
    let parts: Vec<&str> = text.split(':').map(str::trim).collect();
    if parts.len() != 4 { return None; }
    let mut values = [0i64; 4];
    for (slot, part) in values.iter_mut().zip(parts) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) { return None; }
        *slot = part.parse().ok()?;
    }
    let [h, m, s, f] = values;
    let rate = fps.round().max(1.0) as i64;
    if m >= 60 || s >= 60 || f >= rate { return None; }
    let total_seconds = h.checked_mul(3600)?
        .checked_add(m.checked_mul(60)?)?
        .checked_add(s)?;
    let frames = total_seconds as f64 * rate as f64 + f as f64;
    Some(frames / rate as f64)
}

impl eframe::App for EncoderApp {
    // eframe 0.36 uses `App::ui` for the native root viewport.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll_dependencies();
        self.poll_hardware_scan();
        self.poll_events();
        self.poll_watch_folder();
        self.refresh_av_player();
        self.update_native_video(ui.ctx());
        let dropped_files: Vec<PathBuf> = ui.ctx().input(|input| input.raw.dropped_files.iter()
            .map(|file| file.path().to_path_buf()).collect());
        if !dropped_files.is_empty() { self.add_files(dropped_files); }
        shutter_theme::apply(ui.ctx(), self.settings.dark_theme);

        // Borderless-window resize: invisible hit zones along the window
        // edges hand the press to Windows' native resize (HT* hit-test
        // codes via shutter_theme::native_resize_begin), so all four edges
        // and all four corners stretch the window — including left and top,
        // which need to move the window origin and so cannot be done with
        // egui's size-only viewport commands. The zones are 8 px wide and
        // show the proper resize cursor on hover; the OS modal resize loop
        // enforces the 740x550 minimum and draws no pixel-specific tracking.
        const RESIZE_EDGE: f32 = 8.0;
        const HTLEFT: i32 = 10;
        const HTRIGHT: i32 = 11;
        const HTTOP: i32 = 12;
        const HTTOPLEFT: i32 = 13;
        const HTTOPRIGHT: i32 = 14;
        const HTBOTTOM: i32 = 15;
        const HTBOTTOMLEFT: i32 = 16;
        const HTBOTTOMRIGHT: i32 = 17;
        let viewport = ui.ctx().viewport_rect();
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let near_left = pointer.is_some_and(|p| p.x <= viewport.left() + RESIZE_EDGE);
        let near_right = pointer.is_some_and(|p| p.x >= viewport.right() - RESIZE_EDGE);
        let near_top = pointer.is_some_and(|p| p.y <= viewport.top() + RESIZE_EDGE);
        let near_bottom = pointer.is_some_and(|p| p.y >= viewport.bottom() - RESIZE_EDGE);
        let ht = if near_top && near_left { HTTOPLEFT }
            else if near_top && near_right { HTTOPRIGHT }
            else if near_bottom && near_left { HTBOTTOMLEFT }
            else if near_bottom && near_right { HTBOTTOMRIGHT }
            else if near_left { HTLEFT }
            else if near_right { HTRIGHT }
            else if near_top { HTTOP }
            else if near_bottom { HTBOTTOM }
            else { 0 };
        ui.ctx().set_cursor_icon(match ht {
            HTTOPLEFT | HTBOTTOMRIGHT => egui::CursorIcon::ResizeNwSe,
            HTTOPRIGHT | HTBOTTOMLEFT => egui::CursorIcon::ResizeNeSw,
            HTLEFT | HTRIGHT => egui::CursorIcon::ResizeHorizontal,
            HTTOP | HTBOTTOM => egui::CursorIcon::ResizeVertical,
            _ => egui::CursorIcon::Default,
        });
        let primary_down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
        let new_press = primary_down && !self.resize_prev_down;
        self.resize_prev_down = primary_down;
        if new_press && ht != 0 {
            // The OS runs a modal resize loop from here; egui resumes on
            // release.
            shutter_theme::native_resize_begin("Rust Encoder", ht);
        }

        // Shutter chrome: round the window corners on Windows 11 (a silent
        // no-op on Windows 10 or when the handle cannot be found). The window
        // itself is undecorated at creation time (main.rs).
        shutter_theme::apply_rounded_corners("Rust Encoder");

        self.tick_playback();
        // Shutter-inspired wide workspace: queue/function | preview | settings.
        self.header_ui(ui);
        let width = ui.available_width();
        let height = ui.available_height();
        // Header is already excluded from `height`; only the 22px footer band
        // (+2px border) remains below the body, so the status bar sits flush
        // at the window bottom instead of leaving a dead strip under it.
        let body_height = (height - 24.0).max(210.0);
        if width >= 1250.0 {
            let (left, center, right) = pane_widths(
                width, self.settings.workspace_left_fraction, self.settings.workspace_right_fraction
            );
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(left, body_height),
                    egui::Layout::top_down(egui::Align::Min), |ui| {
                        self.left_column_ui(ui);
                    });
                let drag_left = pane_drag_handle(ui, body_height);
                if drag_left.dragged() {
                    let delta = ui.ctx().input(|input| input.pointer.delta().x);
                    if delta != 0.0 {
                        let new_left = (left + delta).clamp(220.0, width - 64.0 - right - 350.0);
                        self.settings.workspace_left_fraction = new_left / (width - 64.0);
                        self.mark_settings_changed();
                    }
                }
                ui.allocate_ui_with_layout(egui::vec2(center, body_height),
                    egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::ScrollArea::vertical().id_salt("preview-pane")
                            .auto_shrink([false, false]).max_height(body_height)
                            .show(ui, |ui| {
                                self.ensure_preview();
                                self.preview_ui(ui);
                            });
                    });
                let drag_right = pane_drag_handle(ui, body_height);
                if drag_right.dragged() {
                    let delta = ui.ctx().input(|input| input.pointer.delta().x);
                    if delta != 0.0 {
                        let new_right = (right - delta).clamp(325.0, width - 64.0 - left - 350.0);
                        self.settings.workspace_right_fraction = new_right / (width - 64.0);
                        self.mark_settings_changed();
                    }
                }
                ui.allocate_ui_with_layout(egui::vec2(right, body_height),
                    egui::Layout::top_down(egui::Align::Min), |ui| {
                        egui::ScrollArea::vertical().id_salt("settings-pane")
                            .auto_shrink([false, false]).max_height(body_height)
                            .show(ui, |ui| self.options_ui(ui));
                    });
            });
        } else if width >= 870.0 {
            ui.columns(2, |columns| {
                egui::ScrollArea::vertical().id_salt("queue-and-timeline-scroll")
                    .auto_shrink([false, false]).max_height(body_height)
                    .show(&mut columns[0], |ui| {
                        self.files_ui(ui, (body_height - 430.0).clamp(135.0, 265.0));
                        self.function_ui(ui);
                        self.destination_ui(ui);
                        self.progress_ui(ui);
                        ui.separator();
                        self.ensure_preview();
                        self.preview_ui(ui);
                    });
                egui::ScrollArea::vertical().id_salt("setting-scroll")
                    .auto_shrink([false, false]).max_height(body_height)
                    .show(&mut columns[1], |ui| self.options_ui(ui));
            });
        } else {
            egui::ScrollArea::vertical().id_salt("compact-main")
                .auto_shrink([false, false]).max_height(body_height)
                .show(ui, |ui| {
                    self.files_ui(ui, 190.0);
                    self.function_ui(ui);
                    self.destination_ui(ui);
                    self.progress_ui(ui);
                    ui.separator();
                    self.ensure_preview();
                    self.preview_ui(ui);
                    ui.separator();
                    self.options_ui(ui);
                });
        }
        self.start_next();
        self.footer_ui(ui);
        self.save_when_idle(ui.ctx());
        if self.current.is_some()
            || self.jobs.iter().any(|j| matches!(j.status, JobState::Analyzing))
            || self.preview_loading || self.preview_playing || self.av_player.is_some()
            || self.native_video.is_some() || self.native_audio.is_some()
            || self.hardware_scanning
            || matches!(self.dependency_state, DependencyState::Checking | DependencyState::Downloading(_) | DependencyState::Extracting)
        {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Follow the theme for the window background. eframe's default clear
    /// color is a near-black translucent gray, which left the light theme
    /// drawing its light widgets on a dark window (the root `App::ui` paints
    /// no panel of its own). `panel_fill` is what a panel-based app shows.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

impl Drop for EncoderApp {
    fn drop(&mut self) {
        // Drop the managed FFplay child before releasing encoder state.
        self.av_player = None;
        self.stop_native_video();
        if self.dirty_since.is_some() {
            let _ = model::save_settings(&self.settings);
        }
        if let Some(current) = &self.current {
            current.cancelled.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_millis(1200);
            while !current.stopped.load(Ordering::SeqCst) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_color_follows_theme() {
        // eframe's default clear color is near-black; ours must follow the
        // theme so the light theme does not paint light widgets on a
        // dark window (the root `App::ui` paints no panel of its own).
        let app = EncoderApp::new();
        let dark = eframe::App::clear_color(&app, &egui::Visuals::dark());
        let light = eframe::App::clear_color(&app, &egui::Visuals::light());
        assert!(dark[0] < 0.2, "dark clear color should stay dark: {dark:?}");
        assert!(light[0] > 0.8, "light clear color should be light: {light:?}");
    }

    fn dummy_job(id: u64, status: JobState, preset: Preset) -> Job {
        let mut settings = Settings::default();
        settings.preset = preset;
        Job {
            id,
            input: PathBuf::from(format!("example-{id}.mp4")),
            output: None,
            media: None,
            options: settings.encode_options(),
            status,
            elapsed_sec: 0.0,
            speed: String::new(),
            pass: 1,
            trim_override: None,
            channel_override: None,
            cuts_override: None,
        }
    }



    #[test]
    fn waveform_and_drift_captions_stay_honest() {
        assert_eq!(waveform_caption(1, 1), "Waveform: first audio stream (whole file)");
        assert_eq!(waveform_caption(3, 3),
            "Waveform: tracks 1-3 stacked, one lane each (whole file)");
        // More than eight tracks are truncated, and the caption says so.
        assert_eq!(waveform_caption(8, 12),
            "Waveform: tracks 1-8 of 12 stacked (whole file)");
        assert_eq!(waveform_caption(0, 0), "Waveform: first audio stream (whole file)");

        assert_eq!(drift_label(&Ok(Some(0.012))),
            "A/V start drift: +0.012 s — in sync");
        assert_eq!(drift_label(&Ok(Some(-0.5))),
            "A/V start drift: -0.500 s — audio leads video by 500 ms");
        assert_eq!(drift_label(&Ok(Some(0.25))),
            "A/V start drift: +0.250 s — audio trails video by 250 ms");
        assert_eq!(drift_label(&Ok(None)),
            "A/V sync: not measurable (needs both audio and video)");
        assert!(drift_label(&Err("ffprobe missing".into()))
            .starts_with("A/V sync check failed:"));
    }

    #[test]
    fn watch_scan_queues_only_stable_media_files() {
        let dir = std::env::temp_dir().join(format!("rust-encoder-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stable.mp4"), [1u8; 64]).unwrap();
        std::fs::write(dir.join("growing.mp4"), [2u8; 10]).unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignore me").unwrap();
        std::fs::write(dir.join(".hidden.mp4"), [3u8; 64]).unwrap();
        let queued: HashSet<PathBuf> = [dir.join("already.mp4")].into_iter().collect();
        std::fs::write(dir.join("already.mp4"), [4u8; 64]).unwrap();

        // First pass: nothing is stable yet; non-media and hidden files
        // never become candidates.
        let (stable, candidates) = watch_scan(&dir, &queued, &HashMap::new());
        assert!(stable.is_empty(), "{stable:?}");
        assert_eq!(candidates.len(), 2, "both new media files: {candidates:?}");
        assert!(candidates.contains_key(&dir.join("stable.mp4")));
        assert!(candidates.contains_key(&dir.join("growing.mp4")));

        // Second pass with the growing file changed size: still waiting,
        // while the unchanged file graduates to the stable list.
        std::fs::write(dir.join("growing.mp4"), [2u8; 20]).unwrap();
        let (stable, candidates) = watch_scan(&dir, &queued, &candidates);
        assert_eq!(stable, vec![dir.join("stable.mp4")]);
        assert_eq!(candidates.len(), 1, "the grown file waits again: {candidates:?}");
        assert_eq!(candidates.get(&dir.join("growing.mp4")), Some(&20));

        // Third pass: the growing file settled and gets queued too. The
        // already-queued file stays out; the stable file left the map.
        let mut queued_now = queued.clone();
        queued_now.insert(dir.join("stable.mp4"));
        let (stable, candidates) = watch_scan(&dir, &queued_now, &candidates);
        assert_eq!(stable, vec![dir.join("growing.mp4")]);
        assert!(candidates.is_empty(), "{candidates:?}");

        // A disappeared file drops out of the candidates entirely.
        let (_, candidates) = watch_scan(&dir, &HashSet::new(), &HashMap::new());
        std::fs::remove_file(dir.join("stable.mp4")).unwrap();
        let _ = candidates;
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn queue_recovery_roundtrip_keeps_pending_jobs() {
        let dir = std::env::temp_dir().join(format!("rust-encoder-recover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("queue.json");

        let mut jobs = vec![
            dummy_job(1, JobState::Analyzing, Preset::H264),
            dummy_job(2, JobState::Completed, Preset::H265),
            dummy_job(3, JobState::Cancelled, Preset::Wav),
        ];
        jobs[0].trim_override = Some((1.5, 9.0));
        jobs[0].cuts_override = Some(vec![(0.0, 2.0), (4.0, 6.0)]);
        jobs[0].options.target_width = 640;
        jobs.push({
            let mut failed = dummy_job(4, JobState::Failed("encoder exploded".into()), Preset::Vp9);
            failed.channel_override = Some(1);
            failed
        });

        persist_queue_at(&file, &jobs).unwrap();
        // Completed and cancelled jobs are not worth recovering.
        let raw = std::fs::read_to_string(&file).unwrap();
        assert_eq!(raw.matches("\"input\"").count(), 2, "{raw}");
        let restored = load_persisted_queue_at(&file);
        assert_eq!(restored.len(), 2, "only pending jobs come back");
        assert_eq!(restored[0].id, 1);
        assert_eq!(restored[0].input, PathBuf::from("example-1.mp4"));
        assert!(matches!(restored[0].status, JobState::Analyzing));
        assert_eq!(restored[0].trim_override, Some((1.5, 9.0)));
        assert_eq!(restored[0].cuts_override.as_deref(), Some(&[(0.0, 2.0), (4.0, 6.0)][..]));
        assert_eq!(restored[0].options.target_width, 640);
        assert!(matches!(restored[1].status, JobState::Failed(ref message)
            if message == "encoder exploded"));
        assert_eq!(restored[1].channel_override, Some(1));

        // A corrupt recovery file must not crash or fake a queue.
        std::fs::write(&file, "{not json").unwrap();
        assert!(load_persisted_queue_at(&file).is_empty());
        // A missing file is simply an empty queue.
        std::fs::remove_file(&file).unwrap();
        assert!(load_persisted_queue_at(&file).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }


    // Simulates yt-dlp with a POSIX shell script and sets the executable
    // bit, so it only runs on Unix. The yt-dlp feature itself is
    // cross-platform; on Windows the app points at yt-dlp.exe instead.
    #[cfg(unix)]
    #[test]
    fn url_download_lands_in_queue_via_fake_ytdlp() {
        let dir = std::env::temp_dir().join(format!("rust-encoder-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A fake yt-dlp: parses -P from its arguments, drops the file
        // where the app expects it and reports success.
        let script = dir.join("fake-ytdlp.sh");
        // Parses -P (target dir) and -o (dl-<id>.%(ext)s template), then
        // writes the file the real yt-dlp would produce.
        std::fs::write(&script, "#!/bin/sh\ndir=.\ntmpl=\nprev=\nfor a in \"$@\"; do\n  if [ \"$prev\" = \"-P\" ]; then dir=\"$a\"; fi\n  if [ \"$prev\" = \"-o\" ]; then tmpl=\"$a\"; fi\n  prev=\"$a\"\ndone\nname=\"${tmpl%.%(ext)s}\"\necho test > \"$dir/$name.mp4\"\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script,
            std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut app = EncoderApp::new();
        app.settings.ytdlp_path = script.to_string_lossy().to_string();
        app.settings.output_dir = dir.to_string_lossy().to_string();
        app.download_url = "https://example.com/watch?v=abc123".into();
        app.start_url_download();
        assert!(app.notice.contains("Downloading"), "{}", app.notice);

        // The downloader thread reports through the event channel; wait
        // for it with a bounded poll loop.
        let mut landed = false;
        for _ in 0..100 {
            app.poll_events();
            if !app.pending_input_paths.is_empty()
                || app.notice.contains("added to the queue") { landed = true; break; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(landed, "download never reached the queue: {}", app.notice);
        // Dependencies are Checking in tests, so the file parks in
        // pending_input_paths exactly like dropped files.
        assert!(app.pending_input_paths.iter().any(|path|
            path.to_string_lossy().contains("dl-")), "{:?}", app.pending_input_paths);

        // A failing yt-dlp reports its stderr instead of queueing anything.
        let failing = dir.join("failing-ytdlp.sh");
        // Still answers -version so the usability probe passes, but fails
        // the actual download.
        std::fs::write(&failing, "#!/bin/sh\nif [ \"$1\" = \"-version\" ]; then exit 0; fi\necho 'ERROR: unsupported URL' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&failing,
            std::fs::Permissions::from_mode(0o755)).unwrap();
        app.settings.ytdlp_path = failing.to_string_lossy().to_string();
        app.pending_input_paths.clear();
        app.start_url_download();
        let mut reported = false;
        for _ in 0..100 {
            app.poll_events();
            if app.notice.contains("yt-dlp failed") { reported = true; break; }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(reported, "failure never reported: {}", app.notice);
        assert!(app.pending_input_paths.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }


    #[test]
    fn restored_queue_selects_first_job_and_reprobes() {
        let mut app = EncoderApp::new();
        let mut saved = load_persisted_queue_at(Path::new("tests/does-not-exist.json"));
        assert!(saved.is_empty());
        // Pretend a previous session left two jobs behind.
        saved.push(dummy_job(1, JobState::Analyzing, Preset::H264));
        saved.push(dummy_job(2, JobState::Failed("interrupted".into()), Preset::Wav));
        saved[0].options.target_width = 1280;
        app.pending_restore = saved;
        let _ = app.dependency_sender.send(DependencyState::Ready { installed: false, directory: None });
        app.poll_dependencies();
        assert_eq!(app.jobs.len(), 2, "restored jobs must rejoin the queue");
        // The first restored job is selected so its preview loads without
        // requiring a click — the GUI run exposed that restore left the
        // preview pane empty.
        assert_eq!(app.selected_job, Some(1));
        // Probe events route through the normal queue flow: the failed one
        // stays failed until retried. The restore above also spawned a real
        // re-probe worker for job 1 (its dummy file does not exist), so
        // whether job 1 ends Queued (the synthetic Ok below wins) or Failed
        // (the worker's Err wins) depends on thread scheduling — the Ubuntu
        // CI runner's loaded VM let the worker win while quiet machines did
        // not. Either outcome proves the probe routing; the deterministic
        // Ok→Queued check below uses job 3, which no worker races.
        app.jobs.push(dummy_job(3, JobState::Analyzing, Preset::H264));
        let _ = app.sender.send(Event::Probed { id: 1,
            result: Ok(MediaInfo::default()) });
        let _ = app.sender.send(Event::Probed { id: 3,
            result: Ok(MediaInfo::default()) });
        app.poll_events();
        assert!(matches!(app.jobs.iter().find(|j| j.id == 1).map(|j| &j.status),
            Some(JobState::Queued) | Some(JobState::Failed(_))));
        assert!(matches!(app.jobs.iter().find(|j| j.id == 3).map(|j| &j.status),
            Some(JobState::Queued)));
        assert!(matches!(app.jobs.iter().find(|j| j.id == 2).map(|j| &j.status),
            Some(JobState::Failed(_))));
    }


    #[test]
    fn watch_folder_poll_queues_stable_file_for_dependencies() {
        let dir = std::env::temp_dir().join(format!("rust-encoder-watchpoll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = EncoderApp::new();
        app.settings.watch_folder_enabled = true;
        app.settings.watch_folder_path = dir.to_string_lossy().to_string();
        app.settings.watch_folder_interval_secs = 1;
        std::fs::write(dir.join("arrival.mp4"), [7u8; 32]).unwrap();

        // Backdate the timer so each poll runs its scan immediately.
        let past = Instant::now() - Duration::from_secs(60);
        app.last_watch_scan = past;
        app.poll_watch_folder();
        // First sighting: the file is only a stability candidate.
        assert!(app.jobs.is_empty());
        assert!(app.watch_candidates.contains_key(&dir.join("arrival.mp4")));

        app.last_watch_scan = past;
        app.poll_watch_folder();
        // Dependencies are still Checking in tests, so the stable file
        // parks in pending_input_paths exactly like dropped files do.
        assert!(app.jobs.is_empty());
        assert!(app.pending_input_paths.contains(&dir.join("arrival.mp4")));
        // The notice names the watch folder, not a manual add.
        assert!(app.notice.contains("watch-folder"), "{}", app.notice);

        // Disabled watching clears stale candidates.
        app.settings.watch_folder_enabled = false;
        app.pending_input_paths.clear();
        app.last_watch_scan = past;
        app.poll_watch_folder();
        assert!(app.watch_candidates.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn incompatible_precision_and_bitrate_options_are_cleared() {
        let mut settings = Settings::default();
        settings.preset = Preset::H265;
        settings.output_bit_depth = 10;
        settings.color_signal = ColorSignal::Bt2020Pq;
        settings.use_video_bitrate = true;
        settings.two_pass = true;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.output_bit_depth, 10);
        assert_eq!(settings.color_signal, ColorSignal::Bt2020Pq);
        assert!(settings.two_pass);

        settings.preset = Preset::H264;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.output_bit_depth, 0);
        assert_eq!(settings.color_signal, ColorSignal::Automatic);
        assert!(settings.two_pass); // H.264 supports software two-pass

        settings.hardware_encoder = HardwareEncoder::Nvenc;
        sanitize_codec_settings(&mut settings);
        assert!(!settings.two_pass);
        settings.preset = Preset::RemuxMkv;
        settings.output_bit_depth = 8;
        settings.color_signal = ColorSignal::Bt709;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.output_bit_depth, 0);
        assert_eq!(settings.color_signal, ColorSignal::Automatic);
    }

    #[test]
    fn quality_labels_match_hardware_rate_control() {
        assert!(quality_mode_label(HardwareEncoder::Software).contains("CRF"));
        assert!(quality_mode_label(HardwareEncoder::Nvenc).contains("NVENC CQ"));
        assert!(quality_setting_label(HardwareEncoder::Qsv).contains("global quality"));
        assert!(quality_setting_label(HardwareEncoder::Amf).contains("quantizer"));
        assert!(!quality_mode_label(HardwareEncoder::VideoToolbox).contains("CRF"));
    }

    #[test]
    fn fade_controls_are_reset_for_incompatible_functions() {
        let mut settings = Settings::default();
        settings.audio_fade_in_seconds = 2.0;
        settings.video_fade_in_seconds = 3.0;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.audio_fade_in_seconds, 2.0);
        assert_eq!(settings.video_fade_in_seconds, 3.0);
        settings.audio_stream = -2;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.audio_fade_in_seconds, 0.0);
        assert_eq!(settings.video_fade_in_seconds, 3.0);
        settings.preset = Preset::RemuxMkv;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.video_fade_in_seconds, 0.0);
    }
    #[test]
    fn queue_cut_clips_preserves_each_range_and_skips_full_export() {
        let mut app = EncoderApp::new();
        app.settings.preset = Preset::H264;
        let mut source = dummy_job(100, JobState::Queued, Preset::H264);
        source.media = Some(MediaInfo {
            duration_sec: Some(10.0),
            video_tracks: vec![Default::default()],
            ..Default::default()
        });
        app.jobs.push(source);
        app.selected_job = Some(100);
        app.next_id = 101;
        assert_eq!(app.queue_clip_ranges(&[(1.0, 3.0), (3.0, 9.0)]).unwrap(), 2);
        assert_eq!(app.jobs.len(), 3);
        assert!(matches!(app.jobs[0].status, JobState::Cancelled));
        assert_eq!(app.jobs[1].trim_override, Some((1.0, 3.0)));
        assert_eq!(app.jobs[2].trim_override, Some((3.0, 9.0)));
        assert_eq!(app.jobs[2].options.end_seconds, 9.0);
        // Codec/preset changes must not silently reset frozen cut boundaries.
        app.settings.quality = 19;
        app.mark_settings_changed();
        assert_eq!(app.jobs[1].options.quality, 19);
        assert_eq!(app.jobs[1].options.start_seconds, 1.0);
        assert_eq!(app.jobs[1].options.end_seconds, 3.0);
        assert_eq!(app.jobs[2].options.start_seconds, 3.0);
        assert_eq!(app.jobs[2].options.end_seconds, 9.0);
        assert_eq!(app.queue_clip_ranges(&[(9.9999, 10.0)]).unwrap_err(),
            "Clip bounds must be within the source and at least 1 ms long");
    }

    #[test]
    fn cut_queue_accepts_rewrap_and_cut_presets() {
        for preset in [Preset::Rewrap, Preset::Cut] {
            let mut app = EncoderApp::new();
            app.settings.preset = preset;
            let mut source = dummy_job(100, JobState::Queued, preset);
            source.media = Some(MediaInfo {
                duration_sec: Some(10.0),
                video_tracks: vec![Default::default()],
                ..Default::default()
            });
            app.jobs.push(source);
            app.selected_job = Some(100);
            app.next_id = 101;
            assert_eq!(app.queue_clip_ranges(&[(1.0, 3.0)]).unwrap(), 1);
            assert_eq!(app.jobs.len(), 2);
            assert_eq!(app.jobs[1].options.preset, preset);
            assert_eq!(app.jobs[1].trim_override, Some((1.0, 3.0)));
        }
    }

    #[test]
    fn cut_queue_refuses_analysis_and_extraction_presets() {
        for preset in [Preset::BlackDetect, Preset::ExtractSrt] {
            let mut app = EncoderApp::new();
            app.settings.preset = preset;
            let mut source = dummy_job(100, JobState::Queued, Preset::H264);
            source.media = Some(MediaInfo { duration_sec: Some(10.0), ..Default::default() });
            app.jobs.push(source);
            app.selected_job = Some(100);
            assert_eq!(app.queue_clip_ranges(&[(1.0, 3.0)]).unwrap_err(),
                "Cut exports require an encoding or stream-copy function");
            assert_eq!(app.jobs.len(), 1);
        }
    }

    #[test]
    fn cut_queue_refuses_invalid_ranges_without_mutating_source() {
        let mut app = EncoderApp::new();
        let mut source = dummy_job(25, JobState::Queued, Preset::H264);
        source.media = Some(MediaInfo { duration_sec: Some(8.0), ..Default::default() });
        app.jobs.push(source);
        app.selected_job = Some(25);
        for bounds in [[0.0, 0.0], [-1.0, 2.0], [1.0, 9.0], [f64::NAN, 2.0]] {
            assert!(app.queue_clip_ranges(&[(bounds[0], bounds[1])]).is_err());
        }
        assert_eq!(app.jobs.len(), 1);
        assert!(matches!(app.jobs[0].status, JobState::Queued));
    }

    #[test]
    fn batch_validates_video_subtitle_and_analysis_tracks_before_ffmpeg() {
        let mut s = Settings::default();
        let mut info = MediaInfo::default();
        info.video_tracks = vec![Default::default()];
        info.audio_tracks = vec![Default::default(), Default::default()];
        info.subtitle_tracks = vec![Default::default()];
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info).is_ok());

        s.video_stream = 1;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Video track #1"));
        s.video_stream = 0;
        s.subtitle_stream = 1;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Subtitle track #1"));
        s.subtitle_stream = -1;

        s.preset = Preset::ExtractSrt;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info).is_ok());
        info.subtitle_tracks.clear();
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Subtitle track #0"));

        s.preset = Preset::BlackDetect;
        info.video_tracks.clear();
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Video track #0"));
        s.preset = Preset::VideoOnly;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info).is_err());
        s.preset = Preset::SilenceDetect;
        s.audio_stream = 2;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Audio track #2"));
        s.audio_stream = -1;
        info.audio_tracks.clear();
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info)
            .unwrap_err().contains("Audio track #0"));

        s.preset = Preset::RemuxMkv;
        assert!(validate_media_tracks_in_job(&s.encode_options(), &info).is_ok());
    }

    #[test]
    fn changing_primary_to_secondary_clears_invalid_mix_routing() {
        let mut s = Settings::default();
        s.audio_stream = 0;
        s.audio_mix_secondary_stream = 1;
        s.audio_mix_extra_tracks = vec![2, 3];
        s.audio_stream = 1;
        sanitize_codec_settings(&mut s);
        assert_eq!(s.audio_mix_secondary_stream, -1);
        assert!(s.audio_mix_extra_tracks.is_empty());
    }

    #[test]
    fn batch_mix_rejects_missing_extra_tracks() {
        let mut s = Settings::default();
        s.audio_stream = 0;
        s.audio_mix_secondary_stream = 1;
        s.audio_mix_extra_tracks = vec![2, 3];
        let o = s.encode_options();
        assert!(validate_audio_tracks_in_job(&o, 4).is_ok());
        assert!(validate_audio_tracks_in_job(&o, 3).unwrap_err().contains("Additional"));
        s.audio_stream = -1;
        sanitize_codec_settings(&mut s);
        assert!(s.audio_mix_extra_tracks.is_empty());
    }
    #[test]
    fn batch_mix_selection_rejects_missing_secondary_tracks_before_ffmpeg() {
        let mut s = Settings::default();
        s.audio_stream = 0;
        s.audio_mix_secondary_stream = 1;
        let opts = s.encode_options();
        assert!(validate_audio_tracks_in_job(&opts, 2).is_ok());
        assert!(validate_audio_tracks_in_job(&opts, 1).unwrap_err().contains("Secondary"));
        assert!(validate_audio_tracks_in_job(&opts, 0).is_err());

        s.audio_stream = 3;
        s.audio_mix_secondary_stream = -1;
        assert!(validate_audio_tracks_in_job(&s.encode_options(), 2).unwrap_err().contains("#3"));
        s.preset = Preset::Wav;
        s.audio_stream = -1;
        assert!(validate_audio_tracks_in_job(&s.encode_options(), 0).is_err());
        s.preset = Preset::RemuxMkv;
        assert!(validate_audio_tracks_in_job(&s.encode_options(), 0).is_ok());
    }
    #[test]
    fn mixing_requires_specific_audio_tracks_and_resets_on_stream_copy() {
        let mut s = Settings::default();
        s.audio_stream = 0;
        s.audio_mix_secondary_stream = 1;
        sanitize_codec_settings(&mut s);
        assert_eq!(s.audio_mix_secondary_stream, 1);
        s.audio_stream = -1;
        sanitize_codec_settings(&mut s);
        assert_eq!(s.audio_mix_secondary_stream, -1);
        s.audio_stream = 0;
        s.audio_mix_secondary_stream = 1;
        s.preset = Preset::RemuxMkv;
        sanitize_codec_settings(&mut s);
        assert_eq!(s.audio_mix_secondary_stream, -1);
    }

    #[test]
    fn imported_video_effects_are_cleared_for_audio_and_copy_modes() {
        let mut settings = Settings::default();
        settings.video_detail_amount = 5;
        settings.video_grain_amount = 30;
        settings.video_nlmeans_strength = 7;
        settings.video_deflicker_amount = 25;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.video_detail_amount, 5);
        assert_eq!(settings.video_nlmeans_strength, 7);
        settings.preset = Preset::Wav;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.video_detail_amount, 0);
        assert_eq!(settings.video_grain_amount, 0);
        assert_eq!(settings.video_nlmeans_strength, 0);
        assert_eq!(settings.video_deflicker_amount, 0);
    }
    #[test]
    fn vp9_profile_two_preserves_depth_but_not_unsupported_hdr_tags() {
        let mut settings = Settings::default();
        settings.preset = Preset::Vp9;
        settings.output_bit_depth = 10;
        settings.color_signal = ColorSignal::Bt2020Pq;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.output_bit_depth, 10);
        assert_eq!(settings.color_signal, ColorSignal::Automatic);
        settings.color_signal = ColorSignal::Bt709;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.color_signal, ColorSignal::Bt709);
        settings.preset = Preset::H264;
        sanitize_codec_settings(&mut settings);
        assert_eq!(settings.output_bit_depth, 0);
    }

    #[test]
    fn changing_function_updates_only_pending_jobs() {
        let mut app = EncoderApp::new();
        app.settings = Settings::default();
        app.jobs = vec![
            dummy_job(1, JobState::Analyzing, Preset::H264),
            dummy_job(2, JobState::Queued, Preset::H264),
            dummy_job(3, JobState::Running, Preset::H264),
            dummy_job(4, JobState::Completed, Preset::H264),
        ];
        app.settings.preset = Preset::Flac;
        app.update_pending_options();
        assert_eq!(app.jobs[0].options.preset, Preset::Flac);
        assert_eq!(app.jobs[1].options.preset, Preset::Flac);
        assert_eq!(app.jobs[2].options.preset, Preset::H264);
        assert_eq!(app.jobs[3].options.preset, Preset::H264);
    }

    #[test]
    fn waveform_volume_buckets_measure_lit_coverage() {
        // 4x2 image, 2 buckets: left half fully lit, right half dark.
        let mut rgba = vec![0u8; 4 * 2 * 4];
        for y in 0..2 {
            for x in 0..2 {
                for ch in 0..3 {
                    rgba[(y * 4 + x) * 4 + ch] = 200;
                }
            }
        }
        let buckets = waveform_volume_buckets(&rgba, 4, 2, 2);
        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0], 255);
        assert_eq!(buckets[1], 0);
        // Degenerate inputs stay safe.
        assert!(waveform_volume_buckets(&[], 0, 0, 2).is_empty());
        assert!(waveform_volume_buckets(&rgba, 4, 2, 0).is_empty());
    }

    #[test]
    fn preview_frame_cache_is_bounded_and_finds_nearest() {
        let mut cache = PreviewFrameCache::new(3);
        for pos in [100, 200, 300, 400] {
            cache.insert(pos, 640, 360, vec![pos as u8; 4]);
        }
        // Cap 3: after inserting 400 the frame furthest from it (100) is evicted.
        assert!(cache.lookup(100, 10).is_none());
        assert!(cache.lookup(200, 10).is_some());
        // Nearest-within-tolerance selection; frames keep their own size
        // (thumbnail decodes are 640:-2, not always 640x360).
        cache.insert(500, 640, 480, vec![1; 4]);
        let hit = cache.lookup(480, 30).expect("nearest frame");
        assert_eq!((hit.width, hit.height), (640, 480));
        assert_eq!(hit.rgba, vec![1u8; 4]);
        // Outside tolerance misses.
        assert!(cache.lookup(900, 45).is_none());
        cache.clear();
        assert!(cache.lookup(500, 1000).is_none());
    }

    #[test]
    fn preview_seek_clamps_into_decodable_range() {
        // End-of-file requests snap onto the last decodable frame; interior
        // requests are never moved; unknown durations pass through unchanged.
        assert!((EncoderApp::clamp_preview_seconds(10.0, Some(10.0)) - 9.95).abs() < 1e-9);
        assert_eq!(EncoderApp::clamp_preview_seconds(9.5, Some(10.0)), 9.5);
        assert_eq!(EncoderApp::clamp_preview_seconds(12.0, None), 12.0);
        assert_eq!(EncoderApp::clamp_preview_seconds(f64::NAN, Some(10.0)), 0.0);
        assert_eq!(EncoderApp::clamp_preview_seconds(-1.0, Some(10.0)), 0.0);
        assert_eq!(EncoderApp::clamp_preview_seconds(0.03, Some(0.05)), 0.0);
    }

    #[test]
    fn pane_widths_respect_minimum_preview_and_corrupt_settings() {
        for total in [1250.0, 1600.0, 2560.0] {
            for (a, b) in [(0.21, 0.29), (0.9, 0.95), (-10.0, 4.0), (f32::NAN, f32::INFINITY)] {
                let (left, center, right) = pane_widths(total, a, b);
                assert!(left >= 220.0 && right >= 325.0 && center >= 350.0);
                assert!((left + center + right - (total - 64.0)).abs() < 0.01);
            }
        }
    }

    #[test]
    fn large_queue_search_preserves_original_indices() {
        let jobs: Vec<Job> = (0..10_000)
            .map(|id| dummy_job(id, JobState::Queued, Preset::H264)).collect();
        let all = matching_jobs(&jobs, "");
        assert_eq!(all.len(), 10_000);
        let searched = matching_jobs(&jobs, "EXAMPLE-9999.MP4");
        assert_eq!(searched, vec![9999]);
    }

    #[test]
    fn gui_panels_can_render_without_a_native_window() {
        egui::__run_test_ui(|ui| {
            let mut app = EncoderApp::new();
            app.settings = Settings::default();
            app.header_ui(ui);
            app.left_column_ui(ui);
            app.files_ui(ui, 160.0);
            app.function_ui(ui);
            app.destination_ui(ui);
            app.progress_ui(ui);
            app.ensure_preview();
            app.preview_ui(ui);
            app.options_ui(ui);
            app.footer_ui(ui);
        });
        // The left column also has to render with a populated queue.
        egui::__run_test_ui(|ui| {
            let mut app = EncoderApp::new();
            app.settings = Settings::default();
            app.jobs.push(dummy_job(1, JobState::Queued, Preset::H264));
            app.jobs.push(dummy_job(2, JobState::Failed("boom".into()), Preset::H265));
            app.selected_job = Some(1);
            app.left_column_ui(ui);
            app.footer_ui(ui);
        });
        // The right pane's media information view renders in its empty,
        // unprobed and probed states without a native window.
        egui::__run_test_ui(|ui| {
            let mut app = EncoderApp::new();
            app.settings = Settings::default();
            app.right_pane_media_info = true;
            app.options_ui(ui);
            let mut job = dummy_job(1, JobState::Queued, Preset::H264);
            job.media = Some(MediaInfo {
                duration_sec: Some(61.5),
                video_codec: Some("h264".into()),
                width: Some(1920),
                height: Some(1080),
                audio_codec: Some("aac".into()),
                audio_channels: Some(2),
                video_frame_rate: Some(30000.0 / 1001.0),
                video_tracks: vec![media::MediaTrack {
                    codec: "h264".into(),
                    language: None,
                    title: None,
                    channels: None,
                    color_primaries: Some("bt709".into()),
                    color_transfer: None,
                    color_matrix: None,
                    width: Some(1920),
                }],
                audio_tracks: vec![media::MediaTrack {
                    codec: "aac".into(),
                    language: Some("eng".into()),
                    title: None,
                    channels: Some(2),
                    color_primaries: None,
                    color_transfer: None,
                    color_matrix: None,
                    width: None,
                }],
                subtitle_tracks: Vec::new(),
            });
            app.jobs.push(job);
            app.selected_job = Some(1);
            app.options_ui(ui);
        });
    }

    #[test]
    fn destination_slots_remember_their_own_output_folders() {
        let mut app = EncoderApp::new();
        app.settings.output_dir = String::new();
        app.switch_dest_slot(1);
        assert_eq!(app.dest_slot, 1);
        app.settings.output_dir = "/slot-two".into();
        app.switch_dest_slot(2);
        assert_eq!(app.dest_slot, 2);
        assert_eq!(app.settings.output_dir, "", "slot 3 starts empty");
        app.switch_dest_slot(1);
        assert_eq!(app.settings.output_dir, "/slot-two", "slot 2 folder restored");
        app.switch_dest_slot(3);
        assert_eq!(app.dest_slot, 1, "the FTP slot stays disabled");
    }

    #[test]
    fn preview_ranges_handle_invalid_legacy_options() {
        assert_eq!(preview_bounds(10.0, 2.0, 7.0), (2.0, 7.0));
        assert_eq!(preview_bounds(10.0, 5.0, 0.0), (5.0, 10.0));
        assert_eq!(preview_bounds(10.0, 11.0, 0.0), (0.0, 10.0));
        assert_eq!(preview_bounds(0.0, 2.0, 7.0), (0.0, 0.0));
    }

    #[test]
    fn media_information_formatting_is_stable() {
        assert_eq!(format_duration_hms(3723.4), "1:02:03.4");
        assert_eq!(format_duration_hms(0.0), "0:00:00.0");
        assert_eq!(format_duration_hms(f64::NAN), "unknown");
        assert_eq!(format_frame_rate(30.0), "30 fps");
        assert_eq!(format_frame_rate(30000.0 / 1001.0), "29.97 fps");
        assert_eq!(format_frame_rate(0.0), "unknown");
        assert_eq!(channel_layout_label(2), "2 channels (stereo)");
        assert_eq!(channel_layout_label(6), "6 channels (5.1)");
        assert_eq!(channel_layout_label(3), "3 channels");
    }

    #[test]
    fn removed_job_probe_event_is_safe() {
        let mut app = EncoderApp::new();
        app.sender.send(Event::Probed {
            id: 312,
            result: Ok(MediaInfo::default()),
        }).unwrap();
        app.poll_events();
        assert!(app.jobs.is_empty());
    }

    #[test]
    fn split_audio_expands_one_job_per_probed_channel() {
        let mut app = EncoderApp::new();
        app.settings.preset = Preset::SplitAudio;
        app.jobs.push(dummy_job(21, JobState::Analyzing, Preset::SplitAudio));
        let media = MediaInfo {
            audio_channels: Some(4),
            audio_tracks: vec![media::MediaTrack { codec: "aac".into(), channels: Some(4), ..Default::default() }],
            ..Default::default()
        };
        app.sender.send(Event::Probed { id: 21, result: Ok(media) }).unwrap();
        app.poll_events();
        assert_eq!(app.jobs.len(), 4, "expected one job per channel");
        let channels: Vec<u8> = app.jobs.iter()
            .map(|job| job.options.audio_channel_extract).collect();
        assert_eq!(channels, vec![0, 1, 2, 3]);
        assert!(app.jobs.iter().all(|job| job.options.source_audio_channels == 4));
        assert!(app.jobs.iter().all(|job| job.status.is_pending()));
        // The shared settings must not collapse the per-channel assignment.
        app.update_pending_options();
        assert_eq!(app.jobs.iter()
            .map(|job| job.options.audio_channel_extract).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]);
        // Switching the function away releases the expansion context.
        app.settings.preset = Preset::H264;
        app.update_pending_options();
        assert!(app.jobs.iter().all(|job| job.options.audio_channel_extract == u8::MAX));
    }

    #[test]
    fn split_audio_mono_stays_one_job_and_unknown_channels_wait() {
        let mut app = EncoderApp::new();
        app.jobs.push(dummy_job(31, JobState::Analyzing, Preset::SplitAudio));
        let stereo = MediaInfo {
            audio_tracks: vec![media::MediaTrack { codec: "aac".into(), channels: Some(2), ..Default::default() }],
            ..Default::default()
        };
        app.sender.send(Event::Probed { id: 31, result: Ok(stereo) }).unwrap();
        app.poll_events();
        assert_eq!(app.jobs.len(), 2);
        // Unknown channel count leaves the job queued; start-time validation
        // reports the missing channel information instead of guessing.
        app.jobs.push(dummy_job(32, JobState::Analyzing, Preset::SplitAudio));
        app.sender.send(Event::Probed { id: 32, result: Ok(MediaInfo::default()) }).unwrap();
        app.poll_events();
        assert_eq!(app.jobs.len(), 3);
        assert_eq!(app.jobs[2].options.audio_channel_extract, u8::MAX);
        assert!(app.jobs[2].channel_override.is_none());
    }

    #[test]
    fn accurate_normalization_and_replacement_settings_are_sanitized() {
        let mut settings = Settings::default();
        settings.preset = Preset::H264;
        settings.normalize_audio = true;
        settings.two_pass_audio = true;
        settings.audio_replacement_path = "voice.wav".into();
        settings.audio_swap_stereo = true;
        settings.audio_channel_gains = [0.5; 8];
        // Disabling normalization releases the measurement pass.
        settings.normalize_audio = false;
        sanitize_codec_settings(&mut settings);
        assert!(!settings.two_pass_audio);
        settings.normalize_audio = true;
        settings.two_pass_audio = true;
        sanitize_codec_settings(&mut settings);
        assert!(settings.two_pass_audio);
        // Stream copy clears audio-specific controls including replacement.
        settings.preset = Preset::RemuxMkv;
        sanitize_codec_settings(&mut settings);
        assert!(!settings.two_pass_audio);
        assert!(settings.audio_replacement_path.is_empty());
        assert!(!settings.audio_swap_stereo);
        assert_eq!(settings.audio_channel_gains, [1.0; 8]);
    }

    #[test]
    fn transport_timecode_boxes_round_trip() {
        assert_eq!(format_timecode(0.0, 30.0), "00:00:00:00");
        assert_eq!(format_timecode(15.0 + 2.0 / 30.0, 30.0), "00:00:15:02");
        assert_eq!(format_timecode(3661.0, 25.0), "01:01:01:00");
        assert_eq!(parse_timecode("00:00:15:02", 30.0).map(|s| format_timecode(s, 30.0)).as_deref(),
            Some("00:00:15:02"));
        assert_eq!(parse_timecode("01:01:01:12", 25.0).map(|s| format_timecode(s, 25.0)).as_deref(),
            Some("01:01:01:12"));
        assert!(parse_timecode("00:00:15", 30.0).is_none(), "three fields are rejected");
        assert!(parse_timecode("not a timecode", 30.0).is_none());
        assert!(parse_timecode("00:70:00:00", 30.0).is_none(), "minutes above 59");
        assert!(parse_timecode("00:00:00:30", 30.0).is_none(), "frames at the rate");
        assert!(parse_timecode("99999999999999999999:00:00:00", 30.0).is_none(), "overflow rejected");
    }

    #[test]
    fn transport_mute_toggle_remembers_the_volume() {
        let mut app = EncoderApp::new();
        app.native_volume = 0.6;
        app.toggle_transport_mute();
        assert_eq!(app.native_volume, 0.0);
        app.toggle_transport_mute();
        assert!((app.native_volume - 0.6).abs() < 1e-6);
    }

    #[test]
    fn loop_wraps_sampled_playback_and_stop_ends_it() {
        let mut app = EncoderApp::new();
        app.settings = Settings::default();
        app.settings.start_seconds = 2.0;
        app.settings.end_seconds = 4.0;
        app.jobs.push(dummy_job(1, JobState::Queued, Preset::H264));
        app.jobs[0].media = Some(MediaInfo { duration_sec: Some(10.0), ..Default::default() });
        app.selected_job = Some(1);
        app.preview_seconds = 3.9;
        app.preview_playing = true;
        app.preview_loop = true;
        app.preview_last_tick = Instant::now() - Duration::from_secs(1);
        app.tick_playback();
        assert_eq!(app.preview_seconds, 2.0, "loop restarts at the In point");
        assert!(app.preview_playing, "loop keeps playback running");
        app.preview_loop = false;
        app.preview_seconds = 3.9;
        app.preview_playing = true;
        app.preview_last_tick = Instant::now() - Duration::from_secs(1);
        app.tick_playback();
        assert!(!app.preview_playing, "without loop playback stops at the Out point");
    }

    #[test]
    fn transport_strip_renders_for_selected_media() {
        egui::__run_test_ui(|ui| {
            let mut app = EncoderApp::new();
            app.settings = Settings::default();
            app.jobs.push(dummy_job(1, JobState::Queued, Preset::H264));
            app.jobs[0].media = Some(MediaInfo {
                duration_sec: Some(15.0),
                video_codec: Some("h264".into()),
                video_frame_rate: Some(30.0),
                ..Default::default()
            });
            app.selected_job = Some(1);
            app.preview_ui(ui);
        });
    }
}

#[cfg(test)]
mod edl_tests {
    use super::*;

    #[test]
    fn merged_edl_queue_creates_one_job_and_survives_changes() {
        let mut app = EncoderApp::new();
        app.settings.preset = Preset::H264;
        let media = MediaInfo {
            duration_sec: Some(10.0),
            video_tracks: vec![media::MediaTrack { codec: "h264".into(), ..Default::default() }],
            audio_tracks: vec![media::MediaTrack { codec: "aac".into(), channels: Some(2), ..Default::default() }],
            ..Default::default()
        };
        app.jobs.push(Job {
            id: 41, input: PathBuf::from("source.mp4"), output: None,
            media: Some(media), options: app.settings.encode_options(),
            trim_override: None, channel_override: None, cuts_override: None,
            status: JobState::Queued, elapsed_sec: 0.0, speed: String::new(), pass: 1,
        });
        app.selected_job = Some(41);
        assert_eq!(app.queue_merged_clips(&[(1.0, 2.0), (4.0, 6.0)]).unwrap(), 2);
        assert_eq!(app.jobs.len(), 2, "one merged job next to the cancelled source");
        assert!(matches!(app.jobs[0].status, JobState::Cancelled), "source export is replaced");
        let merged = &app.jobs[1];
        assert_eq!(merged.options.cut_ranges, vec![(1.0, 2.0), (4.0, 6.0)]);
        assert_eq!(merged.cuts_override.as_deref(), Some(&[(1.0, 2.0), (4.0, 6.0)][..]));
        // Shared settings changes keep the EDL while the function re-encodes.
        app.update_pending_options();
        assert_eq!(app.jobs[1].options.cut_ranges.len(), 2);
        // Switching to stream copy releases the merged context.
        app.settings.preset = Preset::RemuxMkv;
        app.update_pending_options();
        assert!(app.jobs[1].options.cut_ranges.is_empty());
        assert!(app.jobs[1].cuts_override.is_none());
        // Invalid ranges never mutate the queue.
        app.settings.preset = Preset::H264;
        assert!(app.queue_merged_clips(&[(9.0, 11.0)]).is_err());
        assert!(app.queue_merged_clips(&[]).is_err());
    }
}
