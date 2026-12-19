# GOAL-STATE — Rust Encoder full-parity rewrite

## Objective
Full-parity Shutter Encoder rewritten in Rust. Delegate between Lead + Super VL.
Pillars: (1) fully functional, (2) settings/.enc import, (3) visually identical to Shutter Encoder 20.6.

## Ground truth
- Original source: shutter-encoder-20.6/ (JavaFX, 126 .java) — gitignored reference.
- Installed app: C:\Program Files\Shutter Encoder\ (Shutter Encoder.exe; bundled JRE runtime\bin\java.exe; app\Shutter Encoder.jar identical to source; app\Library has ffmpeg.exe/ffprobe.exe + DLLs + exiftool, MediaInfo, 7za, etc.).
- Bundled FFmpeg: N-126390-g9fc8c785e2 full build (x264/x265/vp9/svtav1/aom/nvenc/amf/libass/libvmaf).

## Environment
- Windows, cargo 1.100.0, rustc 1.100.0, edition 2024.
- No java/ffmpeg on PATH — use the bundled ones under C:\Program Files\Shutter Encoder.
- git initialized; identity Chaython <chaython@live.ca>; target/ and shutter-encoder-20.6/ gitignored.
- %APPDATA%\rust-encoder\settings.json exists (app has run before).

## Baseline status
- cargo build: PASS (~33s).
- Unit tests (app::tests): 28 pass.
- FIXED this round: gated the Unix-only yt-dlp shell-script test with #[cfg(unix)] (it broke cargo test on Windows).
- FFmpeg integration tests: previously SKIPPED (no ffmpeg on PATH). Re-running with bundled ffmpeg on PATH for a true baseline.

## Key diagnoses
- Integration tests short-circuit when ffmpeg is absent, so they must run with the bundled ffmpeg to verify 'fully functional'.
- 'Visually identical' needs side-by-side: run installed Shutter Encoder + Rust encoder, screenshot both, compare.

## Routes
- Lead = unsloth Local Qwen (me) + final gate.
- Super VL = nvidia/nvidia/nemotron-3.5-super-vl-120b-a12b (coding workhorse).
- Others: nvidia/nvidia/nemotron-3-ultra-550b-a55b (judgment), nvidia/moonshotai/kimi-k3.1-pro, google/gemini-flash-lite-latest.
- google-secondary NOT available -> single-account mode.

## Next action
- [ ] Confirm integration tests pass with bundled ffmpeg.
- [ ] Launch installed Shutter Encoder, screenshot (ground-truth UI).
- [ ] Launch Rust encoder, screenshot, compare.
- [ ] Create board; delegate visual-parity + .enc-import gaps to Super VL.

## Board
(to be filled)
