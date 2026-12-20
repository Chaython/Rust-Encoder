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
