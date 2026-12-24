# GOAL-STATE — rust-encoder (post-goal, 2026-12-20)

## Repo layout (FINAL as of 2026-12-20 ~7:50)
- Single branch: main (= parity codebase). parity-december-20261220 DELETED (remote+local).
- main tip = 23010a6 merge commit ("Merge December parity work (v1.0.0) into main");
  tree == parity codebase exactly (plus GOAL-STATE.md docs). The two FUNDING.yml
  files were removed 2026-12-20 — funding uses the user's profile-level defaults.
- main's original 232-commit history preserved underneath (merge --allow-unrelated-histories);
  dead flat-layout files from old main removed in the merge; old content stays in history.
- Tag v1.0.0 -> c81a8ae, reachable from main ✓. Release: 
  https://github.com/Chaython/Rust-Encoder/releases/tag/v1.0.0 (zip + sha256).
- Push to main triggered: ci.yml, legacy build.yml (cross-platform), and the legacy
  "Publish rolling release" job (main-gated) which updates a rolling PRERELEASE with
  3-platform zips — existing repo behavior, expected side effect.

## Released: v1.0.0 (2026-12-20)
- Assets: rust-encoder-1.0.0-windows-x86_64.zip + .sha256 (unsigned; SmartScreen note).
- Pipelines: release.yml (tag -> build/zip/sha256/publish), ci.yml (push/PR),
  legacy build.yml kept (smoke test made version-agnostic; rolling job main-gated).

## Post-goal fixes this session (all committed, Chaython)
- 689b645 live-seek scrubbing; 1c12869 histogram bars + arrow-key seek;
  c128569 native resize all edges/corners; 158b7ef histogram visibility fix;
  ece1535 release infra; 956f201 version-agnostic smoke test; 3599e3b image bmp feature;
  c81a8ae scheduling-independent restore test; 53bee25 GOAL-STATE docs.

## Known state
- settings.json: only ffmpeg/ffprobe/dark_theme (rebuild aftermath; user informed).
- VISUAL_PARITY_CHECKLIST.md deferrals remain deliberate.
- Test baseline: 201 passed / 0 failed / 1 ignored (verified on merged main).
- Lag report (~6:23): no measurable cause; machine idle; zombies killed.

## 2026-12-24 parity audit + ESET finding
- Full audit (feature/visual/code) done: NOT full functional parity (missing scene detection, transcription, offline detection, OP-Atom/AS-10, VMAF, inserts, screen capture, FTP/email send); visual close, gaps being fixed (pill radius, window icon, HIGHLIGHT/RED wiring).
- cargo test '63 failures' was ENVIRONMENTAL: ESET Security 20.0.7.0 (C:\Program Files\ESET\ESET Security, ekrn running) blocks writes to %TEMP%/Desktop/C:\Windows\Temp by unknown executables (deterministic; PowerShell/cmd and workspace writes OK). Workaround: `$env:TEMP="$PWD\target\tmp"` before cargo test -> 201 passed/0 failed/1 ignored. Fix: ESET GUI (F5) exclusions for the project folder or test binary; check tray icon -> View log files for the exact blocking rule (behavior-monitor module, ebehmoni.dll, suspected; logs not shell-accessible).
- Docs reconciled same day: README/ROADMAP 61 presets (was '23 functions'), checklist gap statuses, FEATURE_PARITY audit note.

## 2026-12-24 fix session (post-audit)
- Backend hardening (Local Qwen4 fallback; NIM dropped 5x TRANSPORT, Google 429-exhausted): shared run_tool_output spawn helper + ChildGuard kill-on-drop in media.rs/encode.rs/audio_preview.rs; kill errors reported, no silent ignores; test fixtures on crate::media::test_temp_dir() with target/scratch fallback. Lead line-by-line review + verify re-run: PASS.
- UI/visual (Local Qwen4 fallback): HIGHLIGHT #81C6FD -> hover border strokes, RED #E64B3C -> danger buttons (dead_code allows removed); window icon ref/icon.png embedded with fallback; ALL buttons pill-shaped (secondary/danger helpers + 12 transport Button::new). Test-only expect('nearest frame') kept (asserts in-tolerance hit). Lead review + verify: PASS.
- Final gate (mounted Qwen4, read-only): PASS on both tasks + docs; no blocking defects; cleared to commit.
- Merged-tree verification: cargo test 202 passed / 0 failed / 1 ignored (new baseline); cargo build OK; clippy exit 0 (14 pre-existing warnings); identity Chaython.
- Routing log: Google accounts 1+2 each 429 twice (dropped per ladder); NIM children 5x TRANSPORT (retried; final code slices ran on Local Qwen4 = downgraded, reviewed per policy). ESET investigation done by Lead after 2 child TRANSPORT drops.
- User action item: ESET exclusion for the project (see finding above) or keep the TEMP workaround.
- 2026-12-24 late: GPU decoder detection is now FFmpeg-driven (parse `-hwaccels` + per-entry one-frame decode smoke vs a generated fixture); NVENC encode smoke params fixed (128x128@1fps lavfi was rejected by NVENC on RTX 50-series, hiding working NVIDIA); footer status bar sits flush at the window bottom (body_height no longer subtracts the footer twice). Verified on-machine: cuda/d3d11va/d3d12va/amf/dxva2/vulkan decode smokes pass; qsv/videotoolbox correctly disabled. Commits bec3c5e, ed91860 + this fix.
