# Rust Encoder feature-parity roadmap

See [FEATURE_PARITY.md](FEATURE_PARITY.md) for a more granular list. A checked entry means source implementation exists, **not** that independent full-workflow qualification has passed.

## Encoding foundation
- [x] Rust GUI, queued jobs, portable cross-platform CI builds
- [x] Asynchronous metadata/progress, status, error reporting, cancellation
- [x] 61 FFmpeg-backed function presets (src/model.rs), including rewrap, audio extraction, still extraction, subtitles, MD5 and media diagnostics
- [x] Seekable still-frame previews; track language/channel metadata
- [x] Trim, resize, crop, rotate, flips, output FPS, one-pass normalization, stream selection
- [x] YADIF deinterlace, HQDN3D denoise, sharpen, basic color adjustments; mono/stereo/sample-rate conversion and audio gain
- [x] Manual H.264/H.265 GPU encoder selections; saved JSON profiles
- [ ] Verified UI workflow at multiple resolutions, DPI and real OS themes
- [x] Color management: LUT grading, HDR→SDR tone mapping (incl. untagged sources), BT.709/BT.2020 conversion with retagging, HDR10 mastering/CLL metadata
- [x] Watermark overlay (position/scale/opacity), motion-compensated frame interpolation, CFR/VFR mode
- [ ] 12-bit output, advanced deinterlace cadence
- [x] GPU capability detection (async one-frame probe gating) and accurate measured two-pass loudness normalization
- [ ] GPU parameter compatibility/fallback matrix
- [ ] More codecs, containers, formats, professional profiles, caption workflows

## Editing, analysis and specialist tools
- [x] Initial interactive timeline: seeking, In/Out marks, frame stepping and sampled video preview with first-audio waveform
- [x] Optional managed FFplay companion for synchronized audio/video review from a timeline position and Out point
- [x] Continuous 24 FPS embedded video with bounded decoder
- [x] Experimental native stereo PCM audio output via rodio/CPAL, approximate audio-master playback clock and volume
- [x] Audio-only embedded playback, initial PCM prebuffer, and full-length short PCM tail handling
- [x] Playback Pause/Resume with playhead preservation; allow audio to finish after video EOF
- [x] Audio-clock frame staging without overwriting the next frame before presentation
- [x] PCM sample-count playhead ignores decoder-underrun silence (output-device latency still needs calibration)
- [x] Multitrack waveform display (stacked palette lanes, honest captions) and A/V start-drift check from FFprobe start times
- [x] On-screen GUI verification under Xvfb: watch-folder queueing, queue restore across restarts, preview thumbnail, single- and three-lane waveforms, sync button, settings persistence (two real bugs found and fixed)
- [x] Interactive E2E under Xvfb: a real click on Start ran a real encode (valid H.264/AAC output, queue drained)
- [x] Fixed window background not following the theme: eframe 0.36's default clear color is near-black, which left the light theme drawing light widgets on a dark window; clear_color now follows panel_fill (found via E2E screenshots, fixed and unit-tested)
- [ ] Click-driven A/V-sync measurement in the GUI (button renders and the pipeline is tested; the synthetic click could not be landed headlessly)
- [ ] Verified presentation-time-aware native A/V synchronization and multi-point editing (audio output and screen readers remain unverifiable in the sandbox)
- [x] Multi-cut EDL merged export (trim+concat with A/V alignment), track metadata editor, MOV rewrap
- [x] Cut without re-encoding (stream copy) — keyframe-snapped start/end trims
- [ ] XML/EDL project interchange, retiming, more rewrap containers
- [x] Adjustable detection thresholds (noise floor, black pixel share, minimum event length)
- [ ] Offline detection, VMAF and comparative analysis
- [x] Audio track replacement, merging, per-channel pan remix/gains, split-per-channel export and accurate two-pass loudness; separation/stem tools remain open
- [x] Image sequences: PNG/JPEG/TIFF export (filters + collisions verified), numbered-frame import with demuxer rate
- [ ] Still batch, RAW/EXIF (needs exiftool), professional image workflows
- [x] yt-dlp URL download-to-queue (plumbing verified against a scripted yt-dlp double)
- [ ] Transcription/translation and AI imaging utilities (need local models)

## Release quality
- [x] Win/macOS/Linux build, tests, release artifact packaging and executable startup check
- [x] FFmpeg integration test for representative basic operations (Linux CI)
- [ ] Integration test corpus across supported formats, codecs, languages, GPUs and edge cases
- [ ] Bundled dependency options, offline packaging, native installers and code signing/notarization
- [x] Copy-the-FFmpeg-command scripting aid per queued job (POSIX-quoted, shell round-trip verified)
- [x] Watch folders (two-scan stability, media filter) and queue persistence/recovery with own-options restore
- [ ] Crash recovery beyond the queue, updates, keyboard accessibility, localization

## Usability and performance work
- [x] Responsive wide-screen queue / preview / options layout inspired by Shutter Encoder, plus searchable compact queues and grouped functions
- [x] CRF or target video bitrate, peak bitrate, codec speed tiers, thread/GOP controls and faststart preference
- [x] Adjustable pane widths persist across launches; a reset control restores defaults
- [x] Virtualized compact file list renders only visible rows and supports 10,000-file search regression testing
- [ ] Measure frame rendering time and memory with thousands of actual probed files, preserve keyboard focus across pane resizing
- [ ] True two-pass encoding, encoder capability detection, measurable speed benchmarks and a media corpus

- [x] FFmpeg two-pass H.264/VP9 target bitrate with cancellable passes, isolated stats and cleanup
- [ ] Extend tested two-pass support to HEVC and AV1 via encoder-specific pass handling

- [x] Background hardware encoder probing with actual one-frame encoding tests for NVENC/QSV/AMF/VideoToolbox H.264/HEVC

- [x] 8/10-bit software H.265/AV1 pixel format control and tagged Rec.709/BT.2020 PQ/HLG output
- [ ] Source-aware HDR metadata propagation; HDR→SDR tone mapping and LUTs; mastering-display/MaxCLL/MaxFALL; 10-bit GPU capability verification

- [x] Real libx265 two-pass HEVC encoding using nonempty x265-native stats, including Main10 output validation
- [ ] Test true two-pass AV1 with the encoder's native statistics and establish bitrate accuracy
