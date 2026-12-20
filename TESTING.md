# Rust Encoder test plan

## Automated coverage

- Unit tests cover settings migration/JSON, FFprobe parsing, preset mapping, argument validation, progress interpretation, collision avoidance and layout root rendering.
- FFmpeg integration tests generate a 1-second sample A/V clip using lavfi. They exercise H.264 with crop/rotation/fps; MKV/MP4 rewrap; video-only extraction; WAV/FLAC/MP3/AAC; still PNG/JPEG extraction; frame MD5; black/frozen/silent detection and EBU R128 loudness reports. FFmpeg is installed explicitly in Linux CI. Tests skip gracefully if FFmpeg is absent on a local machine.
- GitHub Actions builds Windows/Linux/macOS, tests all targets, runs clippy, packages portable ZIPs and executes the compiled binary with `--version`.
- Synthetic tests do **not** establish codec, platform, professional video or GUI feature parity.

## Required manual desktop acceptance

1. Run at 740×550, 1040×780 and 1440×900, with Windows scaling 100/150/200%, both themes; confirm independent scroll and accessible queue buttons.
2. Drag/drop Unicode or special-character paths; test multiple video, audio-only and damaged files; select files while probes or previews are running.
3. Seek still-frame preview repeatedly, select another file during processing, verify obsolete preview events are discarded.
4. Change a preset while jobs are queued vs running; load/save a profile; verify persisted controls on restart.
5. Exercise start/pause-after-current/cancel/retry on long media; close the GUI while encoding; inspect child FFmpeg processes and temp output cleanup.
6. Test multi-video, multi-audio, subtitle tracks, language tags, existing output path collision, metadata, destination permissions, disk-full and race conditions.
7. Test each hardware backend with supported GPU/driver and actual device, including missing/unsupported encoder error handling.
8. Compare transcodes (duration, stream mapping, frames, audio loudness, color fidelity) against input with FFprobe, perceptual checks and frame hashes.
9. Verify remote/UNC paths, symlinks, long paths, Unicode and non-ASCII filenames on native Windows/macOS/Linux.
10. Verify portable archives on machines **without** developer tools; test executable and external FFmpeg discovery.

## Known limitations

Embedded FFmpeg playback exists but timestamp-accurate synchronized A/V, frame-perfect multi-cut EDL/concatenation, bulk image sequences, complete HDR/color/subtitle workflows, AI/media utilities and full original feature equivalence remain incomplete. One-pass `loudnorm` does not guarantee the integrated loudness target — select accurate two-pass normalization when the target matters. Hardware encoders require compatible FFmpeg binaries and may not support software encoder settings.

## Additional color and audio parity regression coverage

- All advanced settings are serialized with backward-compatible defaults, and are snapshotted into pending encoding jobs.
- Argument tests assert exactly one `-vf`/`-af` chain for combined effects, reject non-finite controls, and reject video/audio processing on stream-copy presets.
- The Linux generated-media integration test now exercises YADIF, HQDN3D, unsharp and `eq` filters with H.264, including mono/48 kHz conversion and audio gain; FLAC additionally verifies resampling and gain.

## Subtitle parity regressions

- **Burn-in**: the `subtitles` filter renders the selected embedded track (`si`) or an external file as pixels. Filenames are escaped for both FFmpeg parsing levels (graph tokens, then filter options) with the `file:` protocol for colon-bearing paths; the escape rules were verified against quote/colon/comma/backslash fixtures because a wrong rule silently drops subtitles. A generated-media test proves burned frames differ from the un-burned reference (framemd5) and that no text subtitle stream remains. FFmpeg's own `-dump_attachment` refuses stored attachment names with spaces ("unsafe" filename check) — a dump-mechanism limitation, not a Rust Encoder defect.
- **External subtitles**: without burn-in the file joins as an additional input (after a replacement-audio input when both are set) and is muxed as the container's text codec; language/title tags apply to the muxed stream. MP4 timed text silently drops stream titles (muxer limitation); the regression verifies titles on MKV.
- **Attachments**: MKV rewrap attaches up to 16 files with per-stream mimetypes (ttf/otf/other); the Extract attachments function dumps every attachment into a collision-safe folder with a manifest, and the round-trip test re-extracts a font byte-identically through the real job worker.

## Audio parity regressions

- **Accurate two-pass normalization**: the worker runs a `loudnorm=print_format=json` measurement pass over the trimmed/filtered program, parses the reported JSON from stderr, and encodes with measured `measured_I/LRA/TP/thresh/offset` linear gain. A Linux integration test encodes a quiet sine to −20 LUFS and re-measures with `ebur128` (±1 LU). Mixing multiple tracks before measurement is rejected.
- **Track replacement**: a second input is joined and `1:a:N` replaces the source audio for video functions; the integration test verifies a single output stream whose duration follows the replacement file. Combination with track mixing or audio-only functions is rejected.
- **Per-channel remix**: per-source-channel gains (0–4), L/R swap and 5.1 layout requests build an explicit `pan` filter; unknown probed channel counts fail closed instead of guessing. Integration tests verify swapped output channels, a muted channel and a 5.1 upmix via per-channel `volumedetect`.
- **Split audio**: the Split audio function expands into one mono WAV job per probed channel after inspection (channel assignment survives settings changes while the function stays selected). Integration tests verify per-channel mono exports where the loud and silent channels differ.

## Experimental native embedded audio playback
- Rust tests validate FFmpeg float PCM arguments, seek/trimming and selected audio-track routing; an additional test confirms the playback clock excludes underrun silence; a nonblocking audio Source test checks that the callback cannot stall waiting for FFmpeg data. Additional tests cover short final PCM blocks, malformed partial sample frames and EOF.
- Linux generated-media integration tests also validate FFmpeg decodes real audio into 48 kHz two-channel f32le samples. Hardware output is **not** tested in headless CI.
- Manual testing must cover Windows WASAPI, macOS CoreAudio, Linux ALSA/Pulse/PipeWire, volume, rapid seeking, device removal, video-only files, audio-only embedded playback, PCM files shorter than the prebuffer threshold, and variable-frame-rate A/V synchronization. Specifically verify Pause/Resume across the In/Out range, and audio finishing after the last video frame. In-app synchronization remains approximate; FFplay is the fallback.

## Default embedded playback and cut toolbar regression plan

- Primary **Play** must use the resolved FFmpeg path, including automatically managed FFmpeg when FFplay is absent; **External playback** must be clearly identified as optional FFplay. Verify actual picture and native audio, start/restart/pause/resume/stop, stop on source selection change, audio-only files, and correct error messages for missing audio devices.
- Confirm video is centered in its preview stage at wide, medium and narrow layouts, without stretching its aspect ratio, clipping timeline tools or creating a 190-pixel high thumbnail.
- Test timeline seeking via scrubbing, ±5 seconds, frame back/forward, jump to selection start/end, Mark In/Out, Go In/Out, Undo marks, Clear In/Out, Trim before and Trim after. Check zero length, end-of-file, invalid/NaN bounds and active playback cancellation during a seek.
- Queue one marked clip and split at the playhead. Verify two independently encoded clips, correct precise trim ranges, source remains untouched, no accidental full-length export, collision-safe distinct output filenames, and the original unmodified queued job is skipped.
- Change codecs and other shared settings after adding multiple cut clips; their individual In/Out ranges must survive updates and retries. Select the queued cut clips and confirm the embedded player honors their locked bounds.
- Stream-copy cuts have keyframe limitations; compare the actual outputs against re-encoded cuts and document precision differences.
- CI unit tests cover cut range validation, queued clip preservation and locked-bound migration. Live desktop interaction and actual GUI/AV output still need manual validation.

## Playback clock queue and video/audio EOF handling
- Deterministic tests cover holding the first future video frame until its audio deadline and draining to the latest frame in video-only playback.
- When video decoding ends, audio playback is intentionally allowed to drain rather than forcibly being cut off. This and Pause/Resume require live desktop validation with real A/V output.

## Continuous embedded silent video decoding
- The Rust decoder module validates Unicode/odd-character arguments, invalid positions and trim bounds.
- Linux FFmpeg integration tests start a real 24 FPS rawvideo stream, verify the returned frame size and cancel without hanging.
- Manual inspection remains required for GPU texture changes, end-of-file, repeated seek/stop, responsiveness and native Windows/macOS codec installations.
- This is **video-only** playback. It is not synchronized native audio/video and frame timestamps for variable-frame-rate files are approximate.

## Optional synchronized A/V companion preview
- Pure Rust tests validate FFplay command arguments for Unicode/shell-metacharacter filenames, fractional seek and Out bounds, invalid/NaN times, no overwrite or shell invocation, and settings migration.
- Manual testing must verify FFplay actually opens and plays with sound on Windows/Linux/macOS, that separate windows exit on Stop, selection changes or application shutdown, and that missing FFplay is reported without freezing the GUI.
- FFplay is **not bundled** in CI ZIPs. This opens a separate synchronized playback window; the embedded Rust egui preview is still sampled and silent. CI compilation and argument tests do not test a live audio device or FFplay UI.

## Sampled preview and trim timeline

- Media integration tests create mixed video/audio FFmpeg fixtures, probe the source frame rate, extract a seeked frame and generate/parse the 900×120 waveform PNG.
- GUI tests check trimmed bounds (including invalid older settings) and preview panels without a window.
- The preview decodes **silent sampled frames** rather than replaying synchronized audio. Multiple rapid scrub requests are serialized per selection; stale results are discarded.
- Manual GUI checks remain essential for scrubbing, repeated switching between files, input focus, small-window layout, memory usage and longer videos.

## FFmpeg launch bootstrap checks

- When FFmpeg/FFprobe both work on PATH, no download is made. The user-data install is only used if needed.
- Launch with neither installed, verify the GUI is responsive while downloading, that the downloaded SHA-256 manifest matches the archive, and that only the executable names are extracted to the application data directory.
- Verify a saved invalid executable override is cleared and queued file imports are probed after installation.
- Verify interrupted downloads, permission failures, unsupported CPU architectures, and offline startup show actionable errors without blocking the GUI.
- Do not include third-party FFmpeg binaries in the project's own release ZIPs without additional licensing review.

## Workspace and bitrate option regression coverage
- Verify three-pane layout at 1250px+ widths, two-column layout at 870px–1249px and stacked layout below 870px; confirm the footer stays visible and both settings and media preview scroll independently.
- Toggle compact queue with many source items and filter by filename; selected, running and failed jobs must keep working even when hidden by filtering.
- Confirm switching between CRF and target bitrate does not supply conflicting FFmpeg flags; verify peak bitrate buffer and GOP/threads/speed settings in the unit tests. Test H.264 actual bitrate output through generated fixture media on Linux CI.
- Software speed presets are codec-specific; manual benchmarking and GPU encoder validation remain necessary.

## Pane sizing and queue virtualization
- Regression tests exercise a 10,000-row filtered queue index mapping and three-pane geometry with corrupted settings, unusually narrow/large fractions and 1250–2560-pixel windows.
- In compact mode the file queue uses egui's fixed-height show_rows API to create only visible widgets. Detailed mode retains variable-height entries for error details and output metadata.
- Manually verify divider drag, settings persistence, Reset layout, filter changes while selecting/removing/retrying/running jobs, and preview size on high-DPI monitors.

- Workspace profile resizing also tests a Windows-safe atomic settings replacement; the old file is never unlinked before a new saved copy is successfully renamed.

## True FFmpeg two-pass bitrate encoding
- Two-pass mode is restricted to software H.264 or VP9 and requires a target bitrate. Hardware, CRF, HEVC and non-video operations reject it explicitly.
- Pass 1 uses the chosen video encoder and filters but disables audio/subtitles and discards video into the null muxer; Pass 2 uses saved encoder statistics and writes the only final output.
- The application keeps the statistics in a job-unique directory and removes it on completion, failure, or cancellation. Progress is labeled Pass 1/2 or Pass 2/2.
- Linux FFmpeg integration verifies both passes run, checks the output with FFprobe, and confirms passlogs do not remain.

## Hardware codec detection
- The background scan verifies both `ffmpeg -encoders` and a real one-frame null output for each hardware codec. Encoders that are listed but lack a working GPU/driver are disabled.
- An existing hardware choice is reset to CPU/software if it cannot be used; users can rescan after FFmpeg/driver changes. Test with actual NVIDIA, AMD, Intel and Apple machines, not just CI virtual runners.

## Pixel depth and color metadata validation
- 10-bit requires software HEVC or AV1; PQ/HLG tagging additionally requires explicit 10-bit selection. Never imply tags convert color, produce HDR from SDR or include static mastering metadata.
- Linux integration encodes 10-bit HEVC with Rec.709 signaling and verifies pix_fmt and all three color fields with FFprobe. Color tag unit tests verify restricted combinations and x265 VUI injection.

## HEVC two-pass regressions
- Do not use only FFmpeg's generic `-pass` for x265: an apparently successful encode can produce an empty pass log.
- libx265 uses `pass=1|2:stats=encode.stats` (in a per-job cwd), verifies the first log is nonempty, and cleans up before finalizing. Relative user source/output paths must still work.
- A Linux FFmpeg media fixture runs the real pair and checks HEVC Main10 pixel format and Rec.709 primaries/transfer/matrix with FFprobe.

- For AV1, generic `-color_primaries`/`-color_trc` alone may yield `unknown` in FFprobe. SVT-AV1 native `color-primaries`/`transfer-characteristics`/`matrix-coefficients` are required; the FFmpeg integration fixture verifies PQ tags explicitly. This test intentionally uses an SDR fixture to examine stream tags only; it does NOT prove an actual HDR signal.

## Color and HDR regressions

- **HDR→SDR tone mapping**: the canonical zscale/tonemap chain (linear-light hable) runs on tagged sources and is verified to retag the output as bt709 SDR. Untagged sources fail with zscale's "no path between colorspaces"; FFmpeg input `-color_*` options never reach the filter graph, so the chain is prefixed with a `setparams` filter that tags the frames as the standard HDR input (PQ/HLG bt2020). Tone mapping a source known to be SDR is rejected.
- **Color space conversion**: BT.709/BT.2020 conversions build a single zscale pass and automatically retag primaries/matrix; explicit signal tags conflict and are refused. Verified end-to-end on a tagged PQ source (output: bt2020nc/bt709/bt2020).
- **LUTs**: .cube/.3dl LUTs apply after conversion with the two-level filter escaping (no `file:` protocol prefix — lut3d uses plain file IO, unlike the subtitles filter). An inverted LUT is verified to change frame hashes.
- **HDR mastering metadata**: 10-bit PQ HEVC exports can emit the BT.2020 mastering display and content light levels through x265-params. Note x265's `L(max,min)` luminance order — units of 0.0001 cd/m². FFprobe side-data verification covers mastering display, MaxCLL and MaxFALL.

## Multi-cut EDL and track metadata regressions

- **Merged clip exports**: marked ranges queue as one re-encoded output through a filter_complex that trims each range's video and audio (per-segment pairing keeps A/V aligned), concatenates, then runs the regular filter chains. Integration tests verify a 0–1 s + 2–3 s export runs exactly 2.0 s with both streams (video and audio-only functions). Two-pass rate control, subtitle burn-in/muxing, audio replacement and mixing are refused for merged exports; ranges survive settings changes while the function re-encodes.
- **Track metadata**: video/audio stream titles and the audio ISO 639 tag apply to the encoded output. MP4 discards per-stream titles (muxer limitation — languages survive); regression asserts titles on MKV and languages on MP4.
- **MOV rewrap**: A/V stream copy into QuickTime without the MP4 faststart flag; container and stream survival verified end-to-end.

## Video filter regressions

- **Frame interpolation**: minterpolate (mci/aobmc/vsbmc) replaces the fps filter at the same chain position. Integration: a 10 fps source exported at 30 fps probes 30/1 and holds ~30 frames (motion synthesis, not duplication: never fewer than the source frame count). Requires an explicit target rate.
- **Timestamp mode**: -fps_mode cfr/vfr is emitted for encodes and stream copies alike; VFR passthrough refuses a simultaneous fixed-rate conversion (validation).
- **Watermark overlay**: the filter_complex feeds the regular chain into a labeled [base], loads the mark through the movie filter (same two-level escaping + file: protocol as subtitles), scales it to a share of the effective width (explicit resize width, else the probed source width), optionally blends via format=rgba,colorchannelmixer, and overlays at the chosen grid position with 2% margins. Integration: a centered 32 px magenta mark at 50% opacity over gray must span exactly 64–95 × 44–75 and blend the center pixel to ≈(191,64,191). Watermarks are excluded from merged clip (EDL) exports.
- **Test-harness pitfall**: every rawvideo decode in tests must pass `-i` before the input path — a bare path argument becomes a second *output* and clobbers the file being measured (a silent rc=0 failure that looks like an empty encode).

## Detection threshold regressions

- Silence/freeze/black detection thresholds reach the exact filter strings (`silencedetect=n/-50.0dB:d=0.500` defaults; custom floor/duration/pixel-share values formatted into the filter). Integration: a middle segment 20 dB under the surrounding audio produces no silence events at the default -50 dB floor but exactly one at -30 dB (note: the lavfi sine source peaks around -18 dBFS — compute segment levels from that, not from the nominal filter gain).
- Thresholds are refused on non-analysis functions and clamped to sane ranges (-100..-10 dB, 0.05–3600 s, 0–100 %).

## Image workflow regressions

- **Sequence export**: a one-second 10 fps source exports exactly ten PNG frames named `..._png_seq_000001.png` … `_000010.png`; the resize filter must reach every frame (probed 80x60). JPEG/TIFF sequences keep the same numbering discipline. The reserved output name is the printf pattern, and `output_path` verifies the first frame FFmpeg would write (`_000001`) is free — FFmpeg's image2 muxer numbers from 1, and its `-n` flag does NOT reliably refuse existing frame files (verified), so the reservation is the real collision guard.
- **Sequence import**: six numbered frames at an explicit 6 fps demuxer rate recombine to a 1.0 s / 6-frame / 6/1 video. Pattern derivation replaces the trailing digit run in the stem (`clip_0001.png` → `clip_%04d.png`); names without digits or entirely numeric stems are refused.
- **Sequences exclude** audio, subtitles, bitrate overrides and bit-depth overrides (validation + UI sanitize).
- **Metadata strip** emits `-map_metadata -1` for image exports. Note: FFmpeg's image2 muxer writes no tags anyway (verified empty with and without the flag), so this is correctness plumbing, not an observable change; true EXIF editing needs exiftool and stays out of scope.

## Scripting aid

- `ffmpeg_command_string` rebuilds the exact invocation (reserved final output, not the temp) with POSIX quoting: plain tokens pass through, everything else is single-quoted with `'\''` escaping. Unit-verified against a name containing spaces and an apostrophe; the emitted form was also executed through `sh -c` to confirm the shell parses it back into the original path.

## Watch folders and queue recovery

- **Watch scan** (`watch_scan`): a file joins the queue only when its size is unchanged across two scans — a still-being-copied file (size changed between passes) waits. Hidden dot files, `.partial`/`.lock` leftovers, unknown extensions and files already in the queue are never candidates. A file removed from the folder drops out of the candidate map; a job removed from the queue is re-queued on a later scan while the file remains in the folder (folder-is-truth semantics, documented in the UI).
- **Poll flow** (`poll_watch_folder`): with a backdated timer, first poll registers the candidate, second poll hands the stable file to the normal add path (which parks it in `pending_input_paths` while dependencies are Checking, exactly like dropped files) and reports a watch-folder notice. Disabling watching clears candidates. The interval is clamped to ≥1 s; scanning is a flat `read_dir` pass, no threads.
- **Queue recovery**: `queue.json` is written atomically (temp + rename) on add/remove/retry and on job completion/failure. Only Queued/Analyzing/Failed jobs persist; Completed/Cancelled are dropped. Restored jobs keep their own saved options, trim/channel/cut overrides and error message, re-probe through the normal flow, and job IDs continue above the restored range. A corrupt or missing recovery file yields an empty queue, never a crash. Unit tests write to temp paths; the real config dir is only touched outside `cfg(test)`.

## URL downloads (yt-dlp)

- `download_args` rejects non-http(s) schemes and any URL containing whitespace or line breaks, and ends with `--` so a URL that begins with a dash cannot be parsed as an option. The output template is unique per download (`dl-<id>.%(ext)s`), which is also how the finished file is found without parsing yt-dlp output.
- The end-to-end test drives the real plumbing through a scripted yt-dlp double (parses `-P`/`-o` from its arguments, writes the expected file): the Downloaded event routes the file into the same pending path as dropped files; a double that fails after answering `-version` produces a `yt-dlp failed` notice with the stderr tail and queues nothing. Real network downloads are not exercised in CI — only our argument building, spawning, discovery and event routing are.
- Upsscaling remains covered by the resize + interpolation controls; background removal and transcription require local AI models and are documented gaps.

## Multitrack waveform and A/V drift check

- **Waveform lanes**: one `showwavespic` lane per audio stream, stacked with `vstack` into a single 900×120 render — lane heights divide the canvas, each lane gets its own palette color, and more than eight tracks truncate to the first eight with the caption saying exactly that ("tracks 1-8 of 12"). The single-track path keeps the original label-less filter because `vstack` requires at least two inputs; `tracks=0` is refused instead of drawing a phantom lane. The integration test builds a real three-audio-stream file and asserts lane count, dimensions and that all three lanes are non-blank; the legacy single-track dimensions stay 900×120.
- **A/V start drift**: measured from real FFprobe `start_time` values per stream (first video vs first audio). The integration test verifies a clean fixture measures ~0, a fixture built with `-itsoffset 0.5` (which shifts the audio stream's own timestamps — `adelay` would only pad silence and keep the timestamps aligned) measures ~0.5 s within AAC edit-list quantization, a video-only file reports "not measurable", and a missing file errors cleanly. Caption formatting (in-sync threshold ±40 ms, leads/trails wording, truncation) is unit-tested, including the honest not-measurable case.
- What stays unverified headlessly: the native playback session's on-screen A/V sync and the accessibility audit — both need a real GUI run and are documented gaps.


## On-screen GUI verification (Xvfb)

The app was actually launched and screenshotted headlessly-on-Xvfb, closing the loop the unit/integration suites cannot:

- **Setup**: `Xvfb :99 -screen 0 1400x900x24` plus two locally extracted deb libraries (`apt-get download libxkbcommon-x11-0 libxcb-xkb1` as non-root, `dpkg -x`, unversioned symlink, `LD_LIBRARY_PATH`) because eframe's X11 keyboard layer needs them; screenshots via `ffmpeg -f x11grab` (`scripts/gui_shot.sh`).
- **Verified on screen**: watch folder auto-queued real files into the GUI (queue shows "Choose files (2)"), probe → Ready states, the video preview thumbnail (testsrc color bars measured by pixel count), the single-lane waveform for a mono-audio file (2447 blue pixels) and the three-lane multitrack waveform for a three-audio-stream file (blue/orange/green lanes each measured at 600+ pixels), the "tracks 1-3 stacked, one lane each" caption, the A/V sync button label, the timeline duration text, settings persistence (the app rewrote settings.json with the watch-folder config), and the three-pane workspace at the new 1280x800 default.
- **Two product bugs found and fixed by this run**: the default window (1040px) opened below the three-pane threshold, so the app shipped its narrow layout by default — now 1280x800; and a restored queue.json left no job selected, so the preview pane stayed empty until the user clicked — restore now selects the first recovered job (regression-tested in `restored_queue_selects_first_job_and_reprobes`).
- **Cross-restart recovery was observed in the real app**: jobs persisted by run one reappeared, re-probed, in run two's queue.
- Not verified headlessly: audio output (no sound device), window management beyond the default size, and screen-reader accessibility.

## Interactive end-to-end GUI test (Xvfb + xdotool)

Beyond the screenshot pass, the UI was driven with real synthetic input (`apt-get download xdotool libxdo3 libxtst6 libxkbcommon-x11-0 libxcb-xkb1`, `dpkg -x`, `LD_LIBRARY_PATH`; harness in `scripts/gui_e2e_v2.py`):

- **Verified by clicking the actual window**: the footer "▶ Start function" button, clicked at its on-screen position, started a real FFmpeg encode of a watch-folder-queued job; the output file `drifted_h264.mp4` is valid H.264 + AAC at the expected 3.0s duration (ffprobe-checked), and the recovery queue drained afterwards — completed jobs are deliberately not persisted, so an empty queue.json after the encode is itself the completion evidence. The watch-folder → queue step was proven on screen (the red notice line) and on disk (queue.json contents) in the same run.
- **Verification method**: assertions prefer deterministic evidence (spawned ffprobe/ffmpeg processes via /proc, output files, queue.json) over OCR, because tesseract is unreliable on small grey-on-dark egui text — it read the same rows in one session and not the next. Click positions for the footer button came from a geometry probe (left-aligned row above the notice line); blind coordinate sweeps are not trusted.
- **Honest gap**: the "Check A/V sync" button renders on screen (its label row was OCR-verified in the 0.9.0 session) and its measurement pipeline is integration-tested on real files, but a synthetic click on it could not be made to land in the headless harness (its row shifts with preview state and the button could not be located reliably by OCR or brightness analysis). The click-driven drift measurement therefore remains GUI-unverified.
- Other harness scripts: `scripts/gui_shot.sh` (screenshot loop), `scripts/click_probe.py`, `scripts/footer_probe.py`, `scripts/geometry_probe.py` (how the footer click coordinates were established), `scripts/find_buttons.py`, `scripts/band_compare.py`.

## Theme root cause: window background did not follow the theme (0.9.2)

The interactive E2E screenshots delivered with 0.9.1 showed glaring light-gray
buttons on a near-black window. Pixel forensics (sampling widget fills and
panel backgrounds across frames) traced it: eframe 0.36's `App::ui` root paints
no panel of its own, so the window background is eframe's **default
`clear_color` — near-black `(12,12,12,180)`** — in *both* themes. In dark mode
that is indistinguishable from a dark panel (the shipped look was actually
near-black clear + dark widgets), but the light theme drew its light widgets
(gray 230 buttons) straight onto that black background. The screenshots had
been captured with the persisted `dark_theme` setting flipped to false by an
earlier headless click-probe, which is why the bad mix showed up there.

Fix: `clear_color` now returns `visuals.panel_fill` (the background a
panel-based egui app would show), guarded by a unit test
(`clear_color_follows_theme`). Verified numerically under Xvfb after the fix:
dark theme renders panels 27 / buttons 60, light theme renders panels 248 /
buttons 230 — both consistent, and the light theme is usable for the first
time. Screenshots `gui-dark-theme.png` and `gui-light-theme.png` document both.
