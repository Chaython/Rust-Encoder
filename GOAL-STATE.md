# GOAL-STATE — rust-encoder (post-goal, 2026-12-20)

## Released: v1.0.0 (2026-12-20)
- Release: https://github.com/Chaython/Rust-Encoder/releases/tag/v1.0.0
- Assets: rust-encoder-1.0.0-windows-x86_64.zip + .sha256 (unsigned; SmartScreen note in notes)
- Tag v1.0.0 at c81a8ae (branch parity-december-20261220); all workflows green:
  Release, CI, Build Rust Encoder (win/ubuntu/macos)
- Pipelines: .github/workflows/release.yml (tag -> build/zip/sha256/publish),
  ci.yml (build+test on parity/main pushes), legacy build.yml kept for main
  (smoke test made version-agnostic; its rolling-release job is main-gated, dormant).

## Post-goal fixes this session (all committed, pushed, Chaython)
- 689b645 live-seek while scrubbing
- e2fff2f waveform-in-strip (stretched texture, superseded)
- 1c12869 histogram bars + arrow-key seek (tap=1 frame, hold=accelerating)
- 79c1d6b native edge resize (egui viewport commands)
- c128569 native resize all edges/corners (WM_NCLBUTTONDOWN HT codes)
- 158b7ef histogram visibility (envelope metric + normalize + 30px strip)
- ece1535 release infra (1.0.0 bump, RELEASE_NOTES.md, ci.yml, release.yml)
- 956f201 legacy smoke test version-agnostic
- 3599e3b image crate bmp feature explicit (ubuntu CI fix)
- c81a8ae restored-queue test scheduling-independent (ubuntu CI fix)

## Known state
- settings.json: only ffmpeg/ffprobe/dark_theme (rebuild aftermath of the earlier
  overwrite incident; user informed; no new clobber — file untouched since 4:00).
- main branch: still old 232-commit history; reconciliation = pending user decision.
- VISUAL_PARITY_CHECKLIST.md deferrals remain deliberate.
- Test baseline: 201 passed / 0 failed / 1 ignored (133 lib + 39 bin + 29 FFmpeg int).
- Lag report (user, ~6:23): no measurable cause — machine idle (2.1% CPU), app light,
  2 zombie ffmpeg orphans killed; suspected my-active-turns load / inherent seek latency.
