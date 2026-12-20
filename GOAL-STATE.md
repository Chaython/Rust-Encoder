# GOAL-STATE — rust-encoder parity continuation (goal-b415807d)

> Recovery doc for goal `goal-b415807d-209b-42bd-b710-75cbf02d4216`
> ("continue parity, make encoder presets importable, add no reencode cutting etc").
> Read this file, verify git state, resume. Update at every milestone.

## Objective
Continue Shutter Encoder parity: (1) make encoder presets importable — extend the
.enc importer beyond its 11 mapped functions; (2) add no-reencode cutting — Shutter's
"Cut without re-encoding" function (stream-copy trim, keyframe-snapped) + allow Rewrap
in cut exports; (3) etc — further parity items in later rounds.

Working dir: C:\Users\Chay\Down\Git\rust-encoder. Lead = Local Qwen (text-only).
Previous goal goal-2e9c38f6 (full parity + visual identity) COMPLETE, user-confirmed.

## Status — round 2 FINAL (2026-12-20): COMPLETE — gate PASS, fixes committed
- Final gate (Local Qwen 'gate', read-only): TASK-1 PASS, TASK-2 PASS, SCOPE PASS,
  4 minor non-blocking findings.
- Gate fixes applied + re-verified (198/0/1 green): (1) dropped the unreachable/
  misleading ReplaceAudio skipped-note in shutter_preset.rs (validate_options already
  errors first with the exact reason); (2) Rewrap/Conform/ReplaceAudio now group under
  'Stream copy' in preset_combo (pre-existing catch-all misgrouping); (3) doc wording
  'keyframe-accurate' -> 'keyframe-snapped' in ROADMAP/FEATURE_PARITY.
- Commit 2d0fbb3 = main work; follow-up commit = gate fixes. Task-3 completed.
- GOAL STATUS: COMPLETE (marked 2026-12-20, goal round 2). Objective achieved:
  .enc presets importable (full Shutter catalog), Cut-without-re-encoding shipped,
  gate PASS, tests 198/0/1. Commits 2d0fbb3 + 5981de4. No further work unless the
  user opens a new goal.
- Parity backlog for future goals (from FEATURE_PARITY): more rewrap containers
  (MXF/AVI/TS), 12-bit output, GPU capability matrix/fallback, true two-pass AV1,
  offline detection/VMAF, EDL interchange. NOT done this round by design.

- Merged test re-run (Lead): 198 passed / 0 failed / 1 ignored
  (133 lib + 36 bin + 29 FFmpeg integration). Baseline was 187/0/1.
- ENVIRONMENT ARTIFACT (not code): the Lead sandboxed pwsh denies test-binary
  file creation in the real %TEMP% (pwsh + its direct children are allowed; the
  freshly built test exe is not — deterministic PermissionDenied code 5 on
  create_dir_all/write in std::env::temp_dir()). Fix: run cargo test with
  $env:TEMP/$env:TMP redirected to target\wtemp (workspace-local). Tests use
  temp_dir() only as generic scratch; nothing depends on real-temp semantics.
  Subagent contexts ran the same suite green without the redirect.
- Lead glue (integration): mapped 'cut without re-encoding' -> Preset::Cut in
  shutter_preset.rs (replaced encimp2's TODO + placeholder test with
  imports_cut_without_re_encoding_as_cut_preset).
- Scratch cleaned (.tmp-jar-strings.ps1, baseline-test.txt); encimp2's scratch
  already removed by it.
- NEXT: final gate (Local Qwen child, read-only, <=30 calls) on the merged diff
  vs base_ref 204e485. Gate PASS -> commit as Chaython -> mark goal progress.
  After commit: continue parity backlog in later rounds (12-bit output, more
  rewrap containers, GPU capability matrix, two-pass AV1, ...).

## Status — round 1 (2026-12-20)
- base_ref: 204e485 (HEAD, clean except this file + untracked VISUAL_PARITY_CHECKLIST.md)
- Test baseline: 187 passed / 0 failed / 1 ignored (124 lib + 34 bin + 29 FFmpeg
  integration). Integration tests need
  $env:PATH='C:\Program Files\Shutter Encoder\app\Library;'+$env:PATH.
- Routes available: unsloth, nvidia, google (NO google-secondary → single-account mode).

## Board (round 1)
- T1 (owner: cutfn, nvidia Super VL) Cut-without-re-encoding: Preset::Cut (stream copy + -ss/-t, keyframe note,
  "cut" output tag), allow Rewrap+Cut in queue_clip_ranges, catalog UI, tests,
  ROADMAP/FEATURE_PARITY lines. Route: nvidia Super VL. Write scope:
  src/model.rs src/encode.rs src/app.rs ROADMAP.md FEATURE_PARITY.md tests/.
- T2 (owner: encimp2, NIM Super VL — FALLBACK: first child 'encimp' on google flash-lite
d  died QUOTA/429 with zero edits, scope verified clean; google-secondary unavailable, so
  ladder step = NIM retry; 2nd concurrent NIM child, aggregate <=30 RPM) .enc importer expansion: map all unambiguous Shutter comboFonctions strings to
  Preset variants (Rewrap/Conform/ReplaceAudio, video+audio codec families, stills,
  detection); skip ambiguous; NO Cut mapping yet (variant lands in T1 — TODO marker,
  follow-up after merge). Route: google flash-lite. Write scope:
  src/shutter_preset.rs ONLY.
- T3 Integration (lead, blocked by T1+T2): review diffs, re-run cargo test on merged
  tree, add Cut .enc mapping (resume T2 child), commit as Chaython, update this file,
  then Final gate (Local Qwen child, read-only, <=30 calls).

## Key diagnoses / pointers
- .enc import exists (src/shutter_preset.rs, "Import Shutter preset…" in ••• menu,
  app.rs ~L1258) but comboFonctions match covers only h.264/h.265/av1/vp9/prores/
  dnxhr/flac/wav/mp3/aac/opus → all other Shutter functions error out.
- Shutter function strings: shutter-encoder-20.6/Languages/en.properties
  (functionCut=Cut without re-encoding, cutOnKeyframesOnly=This function only cuts
  on keyframes, functionRewrap=Rewrap, functionConform=Conform, ...).
- Cut parity facts: Shutter Cut = stream copy (-c copy), cuts only on keyframes;
  Rewrap.class in jar shows `-c copy -map v:0? -map a?`, mergeMultiCuts/cutSegments.
- Rust cut export: app.rs queue_clip_ranges (~L604) allowlist = video()/audio_only()
  presets + RemuxMkv/Mp4/Mov/VideoOnly — Rewrap MISSING (bug). Shared -ss/-t args:
  encode.rs ~L1082. Output tag table: encode.rs ~L1848. Stream-copy tests: ~L4507.
- Merged EDL (cut_ranges) stays re-encode-only (encode.rs L276) — matches need for
  frame-precise concat; do not change.
- Concurrency protocol given to children: compile errors in files outside own write
  scope = concurrent agent mid-edit → sleep 90s, retry (max 4), never edit others' files.
- Children do NOT commit; Lead reviews merged diff, re-runs tests, commits (Chaython).

## Next action (round 2+)
After T3 gate passes: mark goal complete OR continue parity backlog (12-bit output,
more containers MXF/AVI/TS for rewrap, GPU capability matrix, two-pass AV1, ...).

## Post-goal bug fixes (2026-12-20 ~04:00, user-reported)
1. Title-bar drag: FIXED b4f70ba (whole band draggable; controls stay topmost).
2. 'Unable to save settings: Access is denied (os error 5)': app's one-shot
   tmp+rename save hit transient AV/lock contention (app saves had been failing
   since startup; pwsh writes succeeded). FIXED 1439fe2: save_settings_bytes now
   retries 3x with 100/200/300ms backoff. Lib tests 133/0/1 green.
   NOTE: Lead's rename repro test clobbered %APPDATA%\rust-encoder\settings.json;
   reconstructed with Shutter-Library ffmpeg/ffprobe paths + dark_theme (verified
   parses, paths exist). queue.json untouched. Running app (PID 25068) still holds
   in-memory settings; if it ever saves successfully it rewrites the file.
3+4. Preview: 'could not decode preview' at EOF (should hold final frame) and
   delayed frame-step scrolling (should be instant): prevfix + stepfix children BOTH
   died of context exhaustion with ZERO diffs (app.rs exploration too heavy).
   Error ladder: context overflow -> Local. Lead implemented inline:
   - EOF: 7e7d035 — PreviewReady Err holds last frame; clamp_preview_seconds snaps
     requests ~2 frames before end (unit-tested).
   - Frame-step: 8544eeb — PreviewFrameCache (bounded 48, pos-ms -> RGBA) fed by
     native frames + ALL thumbnail results (caching hoisted above the PreviewReady
     gate so prefetch results survive); steps paint instantly on hit, keep current
     frame on miss, prefetch next frame; ensure_preview skips redundant re-decodes.
     Lead review caught a real bug (prefetch results were dropped by the gate) before
     commit. Suite 200/0/1 (one integration flake re-ran green). No gate child: no
     merged teammate work existed; Lead self-review + independent re-run instead.

## Post-goal bug fixes placeholder## Goal goal-4f911538 round log (bug hunt + push)
- Round 2: DISCOVERY — origin (Chaython/Rust-Encoder, public, default main) holds the
  REAL 232-commit history (root 2026-10-14, tip 'Big update' 2026-11-05). Local master
  is a separately re-initialized repo (root f643eba 'Baseline v0.9.2' 2026-12-19) with
  the December parity work + tonight's fixes. UNRELATED histories; trees differ 38 files
  (+8232/-13273). Force-push would destroy upstream history — rejected.
  Three ask_user_question attempts timed out (user absent). Backup tag created:
  backup/local-parity-20261220 -> 7c28fa1 (local). SAFE DEFAULT: push local master to
  new branch parity-december-20261220 (reversible; main untouched). Reconciliation
  (port-to-main / merge / force) remains a USER DECISION — do not force or merge
  without explicit answer. If user returns wanting main updated: port December delta
  onto origin/main case-by-case, verify build+tests, then fast-forward main.

## Prior goal history
- Round 1: found+fixed 3 latent bug classes (0b37226): queue persistence had the
  same one-shot tmp+rename AV-contention bug as settings (errors swallowed with
  let _) -> now shares model::write_atomic_with_retry; save_when_idle dropped
  saves on failure (dirty_since cleared) -> re-arms and retries; 3 integration
  fixture commands ignored ExitStatus -> assert!; 2 dead palette consts marked.
  Suite 200/0/1, zero warnings. Exe rebuilt (4:58:54). App no longer running.
- PUSH PENDING: clone has NO git remote (git remote -v empty). README references
  .github/workflows/build.yml + 'builds of main' but branch here is master.
  ask_user_question for destination TIMED OUT (120s, user absent). Next round:
  retry the question (options: existing URL / gh create private repo / local path);
  gh CLI 2.108.0 available. All commits authored Chaython (verified).
- 'Find other bugs' is iterative: next candidates -> scan let _ = io-swallow sites,
  UI-path unwraps, preview-cache edge cases (job switch during prefetch in flight).

- Round 3: systematic bug sweep — ZERO new bugs. (a) app.rs: 31 unwraps, all in
  tests; UI path uses let-else throughout. (b) production expect/panic sites all
  provably safe: hardware.rs codec() expect is total at its call site (loop pins
  H264/H265, all 4 encoders mapped); dependencies.rs expect is in #[cfg(test)].
  (c) cargo clippy --all-targets: only style lints (collapsible if x15, field-reassign
  x15), no bug-class lints. (d) subtraction/overflow scan: f64 or test-only.
  (e) Headless smoke: --version exit 0 'Rust Encoder 0.9.2', clean exit.
  VISUAL_PARITY_CHECKLIST: 4 documented DELIBERATE deferrals (list fill, pill radius,
  fonts, custom titlebar) — design decisions, not bugs; left alone.
  4th ask_user_question (main reconciliation) timed out again — stop asking每round;
  decision recorded above; user picks it up from reports/GOAL-STATE.

- Round 4: self-review of the frame cache FOUND A REAL BUG I introduced:
  thumbnails decode at 640:-2 (source aspect) but paint_preview_rgba hardcoded
  [640,360] -> egui ColorImage size mismatch => debug-build PANIC when stepping
  frames on non-16:9 media. Fixed: CachedFrame { width, height, rgba } travels
  with the pixels; insert/lookup/paint all dimension-aware; test updated.
  Suite 200/0/1, zero warnings. This validates the 'review your own diff' step.

- Round 5: no new bugs. Port measured HARD (remote restructured to flat layout:
  app.rs/encode.rs at root vs src/ locally; 31 files, ~±9k lines diverge) — port
  prep deliberately NOT attempted; main reconciliation stays a user decision.
  TODO/FIXME scan: zero. preview_stream.rs full review: sound (bounded 2-frame
  channel + try_send drop, pipe dropped before wait, try_wait reaping without
  holding the child mutex, stop()/Drop kill — no zombie/deadlock path).
  Drag fix b4f70ba diff reviewed: sound (extents pre-captured, drag widget
  before controls, ±6px matches band margin).

- Round 6: BEHAVIORAL verification (process-level, no UI automation needed):
  generated 4:3 test video (640x480 -> thumbnails decode 640x480, the exact
  aspect that panicked before the dimension fix). Stage 1: app + user's real
  queue (MiniMax_H3_00007_.mp4) -> alive after 8s, zero stderr (no panic).
  Stage 2: queue seeded with 4:3 video -> probe + preview decode + cache insert
  + paint -> alive after 10s, zero stderr. User queue.json backed up, restored,
  backup removed; test video cleaned. Frame-step BUTTON clicks remain untested
  (needs UIA consent / user eyes), but the decode->cache->paint pipeline is
  verified end-to-end at process level.

- Round 7: cua UIA verification BLOCKED on consent — findApps works (exe path),
  getApp times out pending the user-approval card (user away; only the user may
  answer DSH approval cards). A pending consent card may be on the user's screen;
  approve it to enable UIA frame-step verification, or dismiss it. Reported not-done
  per skill. Fallback: audio_preview.rs full review — SOUND (non-blocking CPAL
  callback w/ underrun silence, 3-block prebuffer + short-clip play fallback,
  playhead from emitted samples only, bounded FIFO + send_timeout backpressure,
  try_wait reaping, Drop->stop, sink-before-stream drop order, exhaustive validation).
  No stray processes. No new bugs found.

- Round 8: EVIDENCE PASS — local master == origin/parity-december-20261220
  (ba32ee4) verified; fresh full suite 200/0/1 green on final tree; working tree
  clean (VISUAL_PARITY_CHECKLIST intentionally untracked); docs scan: only the 4
  recorded deliberate visual deferrals, no open TODOs. cua provider now times out
  even on read-only listApps (60s) — the round-7 pending consent card may be
  wedging the UIA provider; user may need to dismiss it.

- Round 9 (FINAL): objective achieved. All user-reported bugs fixed (drag, settings
  save, EOF preview, frame-step) + 2 latent bug classes found by hunt (queue-save
  AV-contention, dropped-save retry) + 1 self-review bug (cache dimensions). Suite
  200/0/1, zero warnings, exe current, behavioral startup tests pass (real queue +
  4:3 media). Pushed+verified to Chaython/Rust-Encoder branch
  parity-december-20261220 (tip 57c4ba2), all commits Chaython. main reconciliation
  remains an offered follow-up (port/leave/force) — user decision, not part of the
  stated objective. Marking goal complete.

## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)## Prior goal history (abbreviated)
goal-2e9c38f6 COMPLETE 2026-12-20: 187/0/1 tests, .enc import, visual identity
user-confirmed (chrome, layout, pause fix 0c55405, idle preview a8b19e7, BMP pipes
204e485). Full detail in git history and earlier session logs.