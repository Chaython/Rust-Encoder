# Rust Encoder

Rust-native desktop media converter and batch processing tool built with **egui/eframe** and external **FFmpeg/FFprobe** executables. No Java runtime, WebView or Electron. The application and encoder orchestration are Rust; codecs remain provided by FFmpeg.

> **Scope:** This is **not yet a 1:1 replacement** for a fully featured post-production suite. The source can compile on Windows, Linux and macOS, but support for complex editing, AI-assisted processing, RAW, downloads and some professional workflows is still missing. See [FEATURE_PARITY.md](FEATURE_PARITY.md) and [ROADMAP.md](ROADMAP.md).

## Available features

- Desktop GUI with resize-friendly queue and settings, dark/light theme, drag/drop, file picker, a centered **embedded FFmpeg player** with native audio playback where the output device supports it, a waveform and a trim/cut timeline.
- Background FFprobe metadata inspection with video/audio/subtitle track listings (including language and channel count when available).
- Queued jobs, batch execution, retry, pause-after-current, cancellation, FFmpeg progress, safe temporary outputs and non-overwriting filenames.
- **61 function presets** (catalog: `src/model.rs`): video codecs H.264, H.265/HEVC, H.266, AV1, VP8/VP9, ProRes, DNxHD/DNxHR, XAVC, XDCAM, AVC-Intra, Hap, CineForm and more; MKV/MP4/MOV rewrap, stream-copy cut, conform, audio replacement; audio codecs WAV/AIFF/FLAC/ALAC/MP3/AAC/AC-3/Opus/Vorbis/E-AC-3/TrueHD; PNG/JPEG stills and PNG/JPEG/TIFF image sequences; SRT/ASS subtitle extraction; frame MD5; black-frame, frozen-frame and silence detection; EBU R128 loudness reports; per-channel audio split; attachment extraction.
- Encoding controls for CRF, audio bitrate, resize, crop, rotation, flips, output FPS, trim, loudness normalization (one-pass and accurate measured two-pass), manual audio/video/subtitle track mapping. Video restoration/color tools include YADIF deinterlace, HQDN3D denoise, sharpening, brightness, contrast, saturation and gamma. Audio processing supports mono/stereo output, configurable sample rate and gain in dB.
- Optional manual NVENC, Intel Quick Sync, AMD AMF, Apple VideoToolbox selection for H.264 and H.265. FFmpeg must include the selected encoder and compatible drivers; hardware options are probed asynchronously with a real one-frame encode test and gated on success, but full parameter compatibility/fallback across drivers remains limited.
- Save/load JSON settings profiles. Newer settings load older profiles with defaults for unknown fields.

**Limitations:** MKV rewrap copies all streams, whereas MP4 rewrap copies audio/video only (MP4 cannot handle arbitrary stream types). Subtitles for encoded video are converted to a codec appropriate for the container where possible; the source must contain an accessible subtitle track. Audio extraction selects one track. Still-frame extraction exports one frame. Analysis functions scan media and save FFmpeg diagnostic reports as text. Additional filters require decoding/re-encoding, and are rejected for stream-copy modes instead of being silently ignored. Loudness normalization is available only for audio/video encoding, not rewrap, analysis, or extraction without audio; switching to a non-encoding function or choosing No audio clears incompatible audio-processing settings. Audio output conversion uses FFmpeg channel conversion and resampling; it is not an isolated per-channel mixer. Analysis thresholds are currently fixed defaults (0.5-second black/frozen/silence intervals, -50 dB silence, EBU R128 loudness). Cut accuracy when stream-copying depends on keyframes. Crop values must fit the input picture. Hardware encoders may require drivers and different rate control options.

## Dependencies

Rust 1.95+ (build only); FFmpeg, FFprobe and optional FFplay **are not included** in the portable archives. FFmpeg and FFprobe can be downloaded automatically on app startup; FFplay is optional and not required for the main Play button. Otherwise put the executables in PATH, beside the binary, or configure paths under *External tools*. A codec can only be used if present in that FFmpeg build. Consult FFmpeg/codec licensing before redistributing binaries.

## Build and test

```sh
cargo build --release
cargo test --all-targets
cargo clippy --all-targets
```

Binary: `target/release/rust-encoder` or `rust-encoder.exe`. Check `rust-encoder --version` without opening a desktop window.

On Ubuntu/Debian, install the GUI dependencies and FFmpeg with:

```sh
sudo apt-get update
sudo apt-get install -y libgtk-3-dev libxkbcommon-dev libwayland-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-render0-dev libssl-dev pkg-config ffmpeg
```

## CI / portable builds

[Build workflow](.github/workflows/build.yml) runs source checks, tests, lint, release compilation, a headless `--version` startup test and uploads portable ZIPs on Windows/macOS/Linux. On Linux it also executes the FFmpeg integration tests against generated media. Binaries are not code-signed or notarized; a successful headless startup test does not prove that every native GUI control renders correctly.

## Automatic FFmpeg setup

Rust Encoder checks **both** FFmpeg and FFprobe as soon as the app launches. When either is unavailable, it downloads the appropriate platform build from [binmgr/ffmpeg GitHub Releases](https://github.com/binmgr/ffmpeg/releases) to the per-user application data directory (`rust-encoder/tools/ffmpeg`). The download runs in a worker thread, requires **no administrator privileges**, and displays the current stage in the GUI. Builds are checked against the upstream SHA-256 checksum manifest before any executable is installed.

Previously working binaries on PATH and valid manually configured executable paths are respected. Invalid overrides are cleared after successful installation. File imports made during setup are queued until FFprobe is ready. If automatic download fails (network/permissions/unsupported architecture), use **Recheck / install tools** or supply executable paths under **External tools**.

The automatically downloaded FFmpeg binaries are **separate third-party GPL media software**, not included with Rust Encoder's rolling-release ZIP. Installation requires an Internet connection, and supported platforms are Windows/Linux/macOS on x64/ARM64; see the upstream release for build licensing and provenance.

## Rolling release

Every successful build of `main` updates the [Rolling prerelease](https://github.com/Chaython/Rust-Encoder/releases/tag/rolling) with verified Windows, Linux, and macOS portable ZIPs and `SHA256SUMS.txt`.
All three platforms must finish compiling and testing before the release is updated. Pull requests and version-tag builds cannot overwrite the rolling release.
The reusable `rolling` tag advances to the exact tested commit; the release URL stays the same between builds.
FFmpeg, FFprobe, optional FFplay, code signing, and native installers are **not** included in these portable archives.
## Streamlined workspace and encoding performance

The desktop layout is adaptive, with draggable pane handles whose proportions persist between launches: **three separate panes** on a wide screen (searchable file queue and function selector; large central media preview; independently scrolling encoding options). Medium screens use two columns and narrow windows stack panels. A **Compact** queue option uses egui virtual scrolling to render only visible jobs, even in large batches; turn it off for detailed file cards and per-job metadata. Presets are grouped by video, stream copy, audio, images/subtitles and analysis.

Video functions now support **constant-quality (CRF) or target-bitrate** encoding (including optional real two-pass software H.264/H.265/VP9), a configurable optional peak bitrate/buffer, Fast/Balanced/Quality software encoder speed, a CPU thread limit, adjustable GOP/keyframe interval and MP4 faststart toggle. AV1, VP9, x264 and x265 use codec-appropriate speed controls. NVENC target-bitrate encoding explicitly selects VBR rate control; NVENC constant-quality mode uses CQ with VBR and zero average bitrate. Actual encoder support still depends on driver and FFmpeg version. Hardware choices are probed asynchronously when FFmpeg becomes available: a codec must be listed and must successfully encode a one-frame test clip on the actual device/driver before it is selectable. The GUI supports rescanning after hardware or FFmpeg changes. Target-bitrate support still depends on hardware and driver capabilities.

For identical output quality, speed settings change encoding time and compression efficiency rather than promising a universal speedup; the hardware backend and video filters remain performance bottlenecks. Estimates based on input duration and video/audio bitrates are approximate, not guarantees. Existing JSON profiles load with backward-compatible defaults.

## Embedded playback and cut controls

**Play** now decodes through the same configured, bundled or automatically managed **FFmpeg** used by embedded preview. It does **not** require FFplay. The video is enlarged and centered within the preview pane. **Pause** retains the playhead for a decoder restart on **Resume**; **Stop** closes the embedded decoders. **External playback (optional FFplay)** remains available as a separately labeled fallback, and requires a working FFplay executable. Native audio output needs a supported device. Playback timestamps are approximate for some variable-frame-rate sources and do not yet have calibrated zero-drift A/V synchronization.

Use the timeline to scrub, step backward/forward one frame (where video is present), jump back/forward five seconds, jump to the selected clip start/end, mark **In** and **Out**, **Go In/Out**, **Undo marks** and **Clear In/Out**. **Trim before/after playhead** adjusts the retained range without changing the input file.

**Queue selected cut** exports a marked range as its own clip. **Split at playhead** queues the two ranges before/after the cursor as **two separate output files**. Both actions preserve the cut bounds per queued job, even if other encoder settings are changed afterward; the original full-length queued export is skipped to avoid accidental duplicate exports. The source media is never modified. Clips are encoded with the currently selected encoding or stream-copy preset. Stream-copy cutting is keyframe-inexact; encoded outputs can cut at decoded frame boundaries subject to timestamps and codec behavior. **These are separate clip exports, not multi-cut timeline concatenation or an EDL.** Video frame rate is estimated from FFprobe; variable-frame-rate sources need special care.

## Basic audio frequency filters

The encoding settings now include independent high-pass and low-pass cutoffs (20–20,000 Hz, with 0 disabling either filter). These use FFmpeg's `highpass` and `lowpass` audio filters, and reject combinations where the high-pass frequency is at or above the low-pass frequency. The encoder also provides a single-band parametric EQ (20–20,000 Hz center, -24 to +24 dB gain) using FFmpeg's `equalizer` filter. The encoder also offers five independent graphic EQ bands at 100, 300, 1000, 3000 and 10000 Hz (each ±24 dB), chained through FFmpeg equalizer filters. Full Shutter Encoder EQ parity—matching its precise band frequencies, widths and preset transfer curves—still needs testing and implementation. Shutter's video-level `caseLimiter` now maps to a broadcast/legal-range FFmpeg `limiter` filter (nominal levels 16–235 for 8-bit and 64–940 for 10-bit output). It is a video clipping operation, not an audio dynamics limiter. Nonstandard source pixel formats and higher bit depths still need dedicated parity testing.

## Shutter-compatible video detail and exposure filters

The video controls now support four Shutter Encoder-equivalent processing settings. Preset import reads each enabled checkbox and its saved slider instead of approximating it with unrelated filters:

- **Details (-10 to +10):** `smartblur=1.0:<negative slider / 10>`, including blur and sharpening.
- **Grain (0–100):** `noise` using Shutter's integer strength conversion, `slider / 5`.
- **Denoise (0–10):** FFmpeg `nlmeans` with Shutter's patch size, strength, and search radius tiers. Rust Encoder's existing HQDN3D option remains separate.
- **Smooth exposure (0–100):** `deflicker` using Shutter's 2–129-frame smoothing calculation.

The broadcast video limiter converts its filter input into a known 8-bit or 10-bit pixel format *before* clipping; this avoids applying 10-bit thresholds to an 8-bit source. ProRes retains its 10-bit 4:2:2 format and DNxHR retains 8-bit 4:2:2. FFmpeg filters run on the CPU, so these effects can increase transcoding time. Full LUT, motion-adaptive, Vulkan and color-workflow parity remains unfinished.

## Mix up to eight audio tracks

When video or audio is being re-encoded, select a **specific primary audio track**, a **different secondary track**, and optionally up to six additional audio tracks. FFmpeg `amix` combines the selected tracks into one encoded stream with normalized levels; gain, EQ, loudness, timing and fades apply **after** mixing. Existing two-track saved profiles remain compatible. Source tracks not selected for the mix are not copied. Embedded audio preview decodes the same track mix (but does not apply all export-only audio effects). Mixed tracks are checked per file in batch queues before starting FFmpeg. Mixing is disabled for stream-copy and analysis; two-pass encoding mixes audio only on the final pass. The Shutter `caseMixAudio` checkbox is not automatically imported because its saved arrangement may describe different routing.

## Audio synchronization offset

Encoding presets now support a signed **audio offset in seconds**. Positive values delay audio using FFmpeg `adelay`; negative values advance audio by trimming its beginning and resetting timestamps. This requires an enabled, re-encoded audio stream. Shutter Encoder `.enc` audio-offset frame counts import only when an explicit conform FPS is available; without a known source timebase the importer warns instead of guessing. When a positive offset is combined with fade-in, the fade begins when the delayed audio becomes audible rather than fading the inserted silence. This is a timing adjustment, not full per-track audio routing.

## Audio and video fade-in effects

Audio and video encoding functions support independent **fade-in and fade-out durations (seconds)**, implemented with FFmpeg `afade` and `fade` filters. Duration `0` disables each effect. Fade processing is relative to the trimmed output, and an audio fade requires an enabled audio stream. **Fade-out currently requires an explicit trim end**: the encoder computes the final fade timestamp from that bounded duration and refuses unbounded fade-outs rather than buffering entire streams with reverse filters.

Shutter Encoder stores transition lengths as **frame counts**; `.enc` imports translate fade-in lengths only when an explicitly enabled integer conform frame rate supplies the exact timebase. If no conform frame rate is stored, the importer reports frame-based fades instead of guessing. Standard 1001-based fractional conform frame rates are supported. Shutter normalization targets from -31 to -5 LUFS are imported into Rust Encoder's configurable one-pass loudnorm target. Targets outside this range are reported rather than silently substituted. Shutter fade-outs still require a corresponding imported trim end, so are currently reported as not transferable. Other complex transitions remain unsupported.

## Importing Shutter Encoder presets (.enc)

Use **Import Shutter preset…** in the header's **•••** overflow menu to select an existing Shutter Encoder `.enc` preset. These files are XML documents containing saved UI component names and values; they are **not** Rust Encoder JSON profiles. You can find Shutter Encoder's user presets in the `Documents/Shutter Encoder/Functions` directory on typical installations.

Import is **best effort, not full parity**. Currently mapped: H.264, H.265, AV1, VP9, ProRes, DNxHR and several audio functions; recognized hardware choices; MP4 faststart, audio normalization, audio bitrate, numeric target/peak video bitrates, compatible two-pass mode, GOP length, deinterlacing, forced 48 kHz audio resampling, configurable -31 to -5 LUFS normalization, rotation (including -90°), horizontal mirroring, compatible audio/video fade-in transitions, broadcast-range video limiting, four detail/grain/denoise/exposure filters, and conform frame rates. Fractional conform rates 23.98, 29.97 and 59.94 FPS are imported as exact 24000/1001, 30000/1001 and 60000/1001 ratios. Unsupported functions are refused. Existing output folder, FFmpeg/FFprobe/FFplay paths, and UI preferences are preserved; active encodes are unaffected. The original `.enc` file is read-only and never rewritten. A result message lists mapped settings and **all unmapped enabled checkbox controls** found in the XML, rather than only a small predefined list. The importer also explicitly warns for active fades, audio offsets, audio mixing/splitting, custom audio codec overrides, advanced color filters, crops, output/tune/level/quality overrides, and other non-equivalent processing controls. Non-checkbox values that cannot be mapped may still need manual review.

**Important:** Legacy presets can contain hundreds of options; features such as complex color filters, overlays, non-numeric bitrate modes, trim logic, and arbitrary extra FFmpeg arguments are **not imported**. Review all settings before encoding. A successful import is not confirmation of 1:1 behavior.

## Media output / presets

1. Add source files via picker or drop. Wait for FFprobe to inspect them.
2. Choose a function. Current settings apply to queued jobs. Active and completed jobs are unaffected by later changes.
3. Optionally configure video and audio streams, filters, trim and destination. If transcoding with hardware, verify your FFmpeg encoder list with `ffmpeg -encoders`.
4. Start function. A queued job gets a unique name such as `_h264.mp4`; failed/cancelled partial files are not committed as outputs.
5. Use *Save profile* and *Load profile* (both in the header's **•••** overflow menu) to exchange JSON profiles; settings also persist automatically.

## License

Rust Encoder source is GPL-3.0-or-later; see [LICENSE](LICENSE). It is not affiliated with any other media encoder GUI. FFmpeg and optional external utilities have their own licenses.

## Timeline and media inspection

- Click or drag the timeline to seek a source file. Step forward/back by the probed frame duration; playback previews up to 4 silent still frames per second, decoded asynchronously via FFmpeg.
- The right pane switches between **Encoding settings** and **Media info**: the media view lists the General, Video, Audio and subtitle details FFprobe already reported for the selected file — duration, container, codecs, resolution, frame rate, color tags and channel layout. Selecting another file updates it; nothing is probed twice.
- Mark In, Mark Out or clear the selection directly on the timeline. Marks update shared trim settings for all queued jobs; running jobs do not change. Stream-copy cuts remain keyframe-inexact.
- An FFmpeg `showwavespic` waveform of the first audio stream appears under the preview. Waveform generation runs off the GUI thread and can take time for long media.
- **Synchronized audio/video preview:** use **Play A/V (FFplay window)** from the timeline. Rust Encoder discovers FFplay beside the configured FFmpeg, beside the application, or in PATH; an explicit FFplay path can also be set under **External tools**. The external player starts at the timeline playhead and stops at the selected Out point, and is stopped when changing files or closing Rust Encoder. Playback controls within the FFplay window remain separate from the egui timeline.
- **Native continuous embedded A/V and audio-only playback (experimental):** choose **Embedded A/V** to decode video frames in a bounded 24 FPS stream and, when an audio track exists, decode stereo 48 kHz PCM into a bounded Rust rodio/CPAL output stream. Volume is adjustable. The preview uses rodio's playback clock as a guide to video timing, dropping late frames or holding early frames. Audio-only media can now play directly from the timeline. The clock counts real consumed PCM samples, not silence inserted during underruns. A short prebuffer reduces startup underruns, and the decoder preserves the final partial PCM block at EOF. Pause/Resume preserves the playhead and restarts the decoder at that position, while the audio tail continues if the video decoder finishes first. Both FFmpeg subprocesses are stopped on seeking, changing files, or exiting. Linux builds require ALSA development headers.
- Embedded audio/video synchronization is **experimental** and uses independent FFmpeg decoders with approximate timestamps, not exact source PTS; device latency and variable-frame-rate clips may drift. FFplay remains the reliable synchronized A/V alternative. A proper shared demux/decode clock, multitrack editing and frame-accurate editing remain future milestones.

### Video precision and color tags

For H.264/H.265/AV1/VP9, the codec pane now offers an encoder-default or explicit 8-bit 4:2:0 pixel format. **Software H.265, AV1 and VP9** additionally offer 10-bit 4:2:0 (HEVC Main10 or VP9 Profile 2 as appropriate). VP9 Profile 2 depends on a compatible libvpx-vp9 build; HDR PQ/HLG signaling remains limited to software H.265 and AV1. The color signal options are automatic, BT.709 SDR, BT.2020 PQ/HDR10 and BT.2020 HLG. HDR metadata choices require 10-bit H.265/AV1, and H.265 writes the corresponding x265 VUI tags. These are **metadata only, not tone mapping, grading, gamut conversion or SDR-to-HDR**: select HDR signaling only for source footage already mastered in the specified transfer. The program does not guarantee HDR10 static mastering metadata (MaxCLL/MaxFALL) yet. Hardware 10-bit output is disabled until hardware-specific compatibility checks are implemented.

### Genuine two-pass HEVC (x265)

H.265/HEVC now supports two-pass target-bitrate software encoding. It uses **x265-native `pass` and `stats` parameters**, rather than relying on FFmpeg's generic `-passlogfile`, which can return success without producing usable x265 statistics. Both passes run in an isolated per-job working directory; relative input/output paths are resolved to absolute paths; pass-one stats must exist and be nonempty. The directory is cleaned on success, error, or cancellation. This can be combined with Main10 output and explicit Rec.709/PQ/HLG signaling. Full HDR10 mastering metadata and true tone-mapping remain unimplemented.

**Color metadata reliability:** FFmpeg generic color switches may not populate AV1 sequence metadata in every SVT build. Explicit AV1 color signal selection now sends matching `-svtav1-params` color primaries, transfer and matrix; x265 uses native VUI. Integration tests verify these metadata fields with FFprobe. Selecting an HDR tag on SDR footage remains a potentially incorrect retag, NOT a color transform; do not use HDR tags unless the input is already HDR-mastered.

<!-- chaython-funding:start -->
## Support development

[GitHub Sponsors](https://github.com/sponsors/Chaython) · [Patreon](https://patreon.com/Chaython) · [Buy Me a Coffee](https://buymeacoffee.com/chaython) · [PayPal](https://paypal.me/ChaythonM)

Cryptocurrency donations:

- Ethereum (ETH): `0x201B6E0B0282BBAE1592C24f9CbD39009A70F7d7`
- Bitcoin (BTC): `32o7JmXgFcs4R1SbcLLVKQCRw9KHkhneJi`
- Solana (SOL): `BDicyUL9zizDeYBLw8oBwotv6jtHotLLQD7Bcqg2atLk`
- **USDC (Base network):** `0xBeD35dcAd9F1A32459B3C0DF004371EBE939E760`

**Send USDC only on Base.**
<!-- chaython-funding:end -->
