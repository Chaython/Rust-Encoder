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
- [ ] List area filled #232528.  *** KNOWN GAP: currently NOT C35-filled (deferred). ***

## 6. Controls
- [ ] Buttons: Shutter uses a full 'pill' radius. *** KNOWN GAP: Rust currently radius ~15. ***
- [ ] Combos/text fields radius ~15; checkboxes ~8; progress bars fully rounded.
- [ ] Accent/selection #669ECC; hover #81C6FD; destructive red #E64B3C.

## 7. Status bar (footer)
- [ ] #232328 band + a #2D2D2D top border line.

## 8. Typography  *** KNOWN GAP ***
- [ ] Shutter: title 'Magneto', body 'FreeSans', bold 'Montserrat'. Rust uses egui bundled fonts (close, not identical).

## Known gaps — scrutinize these most
1. File-list C35 fill (deferred).
2. Pill-button radius (deferred).
3. Exact fonts Magneto/FreeSans (deferred).
4. Custom undecorated title bar + window icons (deferred).

Everything else should be a close match. Note: exact pixel-identity across Swing-vs-egui is not fully attainable; the goal is close visual parity.