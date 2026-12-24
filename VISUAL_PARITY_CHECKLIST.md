# Visual Parity Checklist — Rust Encoder vs Shutter Encoder 20.6

Verify the Rust Encoder app matches Shutter Encoder's design. Based on VISUAL_PARITY_SPEC.md + the Shutter palette (Utils.java:116-131).

## How to use
1. Launch the Rust app (target/debug/rust-encoder.exe) and Shutter Encoder; put them side by side.
2. Check each region below; note any difference (color, spacing, layout, element).
3. Report differences to the Lead -> fixed + verified.

## 1. Window & base theme
- [ ] Background dark charcoal #202125 (NOT pure black).
- [ ] Window border #2D2D2D.
- [ ] Primary text #E1E1E1; muted/secondary #787878.

## 2. Header / top bar
- [ ] #232328 status-bar band at the top.
- [ ] Title 'Rust Encoder' strong/large (~20px) light text + a muted version label.
- [ ] Thin #2D2D2D border lines top & bottom.

## 3. Left column (workflow)
- [ ] Stacked: Choose Files -> Choose Function -> Destination -> Progress.
- [ ] Panels on #1E2023.

## 4. Options — collapsible sections
- [ ] 9 collapsible sections (right side).
- [ ] Section body #191B1E, border #2A2C2F, rounded corners (~12px).
- [ ] Section titles light #EBEBF0.

## 5. File / job list
- [x] List area filled #232528 — FIXED: render_file_list_box fills C35 (src/app.rs).

## 6. Controls
- [x] Buttons: ALL buttons pill-shaped (PILL_RADIUS=99) — primary pill_button, secondary/danger helpers, and the 12 transport Button::new with corner_radius (2026-12-24).
- [ ] Combos/text fields radius ~15; checkboxes ~8; progress bars fully rounded.
- [ ] Accent/selection #669ECC; hover #81C6FD; destructive red #E64B3C.

## 7. Status bar (footer)
- [ ] #232328 band + a #2D2D2D top border line.

## 8. Typography  *** FIXED (2026-12-24 audit) ***
- [x] Shutter: title 'Magneto', body 'FreeSans', bold 'Montserrat'. All three .ttf files are bundled under assets/fonts/ and installed via install_fonts().

## Known gaps — status after 2026-12-24 audit
1. File-list C35 fill — FIXED.
2. Pill-button radius — FIXED (all buttons pill-shaped, 2026-12-24).
3. Exact fonts Magneto/FreeSans/Montserrat — FIXED (bundled in assets/fonts).
4. Custom undecorated title bar — DONE (decorations off + custom header with window controls); window icon — FIXED (ref/icon.png embedded at compile time with graceful fallback, 2026-12-24).
5. Hover #81C6FD (HIGHLIGHT) wired into hovered widget borders and destructive #E64B3C (RED) into danger buttons — FIXED (2026-12-24).
Note: the app uses 13 collapsible sections vs the checklist's 9 — an intentional deviation, not a defect.

Everything else should be a close match. Note: exact pixel-identity across Swing-vs-egui is not fully attainable; the goal is close visual parity.