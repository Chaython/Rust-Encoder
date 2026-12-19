# VISUAL PARITY SPECIFICATION — Shutter Encoder 20.6

Source of truth: shutter-encoder-20.6/src/shutterencoder/ (Java/Swing + FlatLaf).
Target: Rust egui/eframe rebuild.
Constraint: This spec is derived 100% from source text (no screenshots). ref/*.svg icons were read as XML text. All color values, bounds, fonts, and layout constants below are exact source values unless marked [not in source].

---

## 1. Window structure

| Item | Source value | Notes |
|------|-------------|-------|
| Window class | javax.swing.JFrame (Main.frame) | Main.java:122 |
| Title | Shutter Encoder | Main.java:853 |
| Default size | 1350 x 731 px (extendedWidth x minHeight) | Main.java:123-124, 868 |
| Small-screen fallback | 1100 x 650 px | Main.java:860-861 (when minHeight > screen height) |
| Minimum size | 332 x 650 px | Main.java:872 |
| Resizable | false (frame.setResizable(false)) | Main.java:873 — OS resize disabled, but a custom corner resize handle exists on the status bar |
| Decorations | setUndecorated(true) — custom title bar | Main.java:874 |
| Window background | Utils.background = (32,33,37) = #202125 | Main.java:851, Utils.java:131 |
| Frame foreground | Color.WHITE | Main.java:854 |
| Root pane border | MatteBorder(0,1,1,1, new Color(45,45,45)) = left/top 0, right/bottom 1px #2D2D2D | Main.java:875 |
| Window shape | Rounded rectangle, corner radius 15 x 15 (AntiAliasedRoundRectangle) | Main.java:876-879 |
| Icon | resources/icon.png | Main.java:882 |
| Default button | btnStart (root pane default button) | Main.java:887 |
| Layout manager | null (absolute positioning) on content pane | Main.java:856 |
| Centered on screen | yes | Main.java:864/869 |
| Splash screen | SplashRenderer JWindow 640 x 368, transparent bg, Montserrat PLAIN 12, v20.6 bottom-right + 2013-2027 bottom-left in c225 (#E1E1E1), indeterminate bar | SplashRenderer.java:45-168 |

### Regions (top-to-bottom, left-to-right)

The content pane uses absolute (null) layout. Three vertical zones:

1. Top bar — full width, height 28, y = 0 (TopBar.java:60-63).
2. Left column — x = 10, width 312: ChooseFiles -> ChooseFunction -> Destination -> Progress (stacked with small gaps).
3. Center — video player (centered in remaining area) + File Information panel on the right side of the player area.
4. Right column — stack of collapsible settings sections, each 312 wide, background c30 (#1E2023), initially collapsed to height 17 (header only), anchored at x = frame.getWidth() (off the right edge) and slid/extended in via UIController.extendSections/changeSections.
5. Status bar — full width, height 22, anchored at bottom (y = frame.getHeight() - 23).

Default vertical stacking of the left column (exact source):
- grpChooseFiles: bounds (10, 30, 312, frameHeight - 423) — ChooseFiles.java:90
- grpChooseFunction: (10, grpChooseFiles.getY()+grpChooseFiles.getHeight()+4, 312, 78) — ChooseFunction.java:114
- grpDestination (JTabbedPane): (12, grpChooseFunction.getY()+grpChooseFunction.getHeight()+6, 308, 168) — Destination.java:66
- grpProgression: (10, grpDestination.getY()+grpDestination.getHeight()+6, 312, 94) — Progress.java:55

Right-column section Y anchors (collapsed, height 17, width 312, x = frame width):
- grpResolution (Image): (frameWidth, 30, 312, 121) — Scaling.java:65
- grpImageFilter (Filter): (frameWidth, 199, 312, 17) — ImageFilter.java:46
- grpImageSequence (Image sequence): (frameWidth, 199, 312, 17) — ImageSequence.java:52
- grpImageAdjustement (Color grading): (frameWidth, 258, 312, 17) — ImageAdjustement.java:53
- grpSetTimecode (Timecode): (frameWidth, 258, 312, 17) — SetTimecode.java:49
- grpColorimetry: (frameWidth, 199, 312, 17) — Colorimetry.java:54
- grpCorrections: (frameWidth, grpImageAdjustement.getY()+grpImageAdjustement.getHeight()+6, 312, 17) — Corrections.java:49
- grpTransitions: (frameWidth, grpCorrections.getY()+grpCorrections.getHeight()+6, 312, 17) — Transitions.java:58
- grpSetAudio (Audio settings): (frameWidth, 343, 312, 47) — SetAudio.java:55
- grpAudio: (frameWidth, 343, 312, 162) — Audio.java:53
- grpSubtitles (Subtitles): (frameWidth, grpOverlay.getY()+grpOverlay.getHeight()+6, 312, 17) — Subtitles.java:73
- grpWatermark: (frameWidth, grpSubtitles.getY()+grpSubtitles.getHeight()+6, 312, 17) — Watermark.java:67
- grpOverlay: (frameWidth, grpCrop.getY()+grpCrop.getHeight()+6, 312, 17) — Overlay.java:84
- grpCrop (Cropping): (frameWidth, grpImageAdjustement.getY(), 312, 17) — Crop.java:69
- grpAdvanced (Advanced features): (frameWidth, 396, 312, 17) — Advanced.java:61
- btnReset: (frameWidth, 569, 309, 21) — Reset.java:44-47

Vertical scrollbar (settingsScrollBar): JScrollBar VERTICAL, width 11, at x = extendedWidth - width - 2, y = topPanel.getHeight() - 4, height frameHeight - topPanel.getHeight() - statusBar.getHeight() + 4, background Utils.background — Main.java:990-997. Visible only when needed.

---

## 2. Top bar (TopBar.topBar())

- topPanel: JPanel, null layout, background Utils.background (#202125), bounds (0, 0, extendedWidth, 28) — height 28.
- topImage: JLabel, background new Color(35,35,40) = #232328, opaque, MatteBorder(1,0,1,0, new Color(45,45,45)) (top/bottom 1px #2D2D2D), bounds (0, 0, topPanel.getWidth(), 24) — a 24px-tall separator band; also the window-drag handle.
- Icons (all JLabel + FlatSVGIcon, CENTER alignment, hover brightens x1.1, press darkens x0.9 via ColorFilter):
  - settingsIcon: resources/settings.svg, 13 x 13 -> opens Settings dialog
  - quit: resources/quit.svg, 15 x 15 -> exits app (or clicks Cancel if encoding)
  - expand: resources/expand.svg, 15 x 15 -> toggle fullscreen
  - minimize: resources/minimize.svg, 15 x 15 -> minimize (shows ReducedWindow unless disabled/encoding)
  - help: resources/help.svg, 15 x 15 -> opens documentation URL
  - newInstance: resources/new.svg, 15 x 15 -> new instance (tooltip)
- Title: lblShutterEncoder, language panelShutter = Shutter Encoder, Font Magneto PLAIN 17 — TopBar.java:378.
- Version: lblV, v20.6, Font mainFont (FreeSans) PLAIN 12, hover -> BOLD 12 — TopBar.java:~382.

---

## 3. Left column — panel-by-panel inventory

### 3.1 Choose files (ChooseFiles.grpChooseFiles())
- Container: CollapsiblePanel(Choose files, displayIcon=false), null layout, opaque=false, bg c30 (#1E2023), bounds (10, 30, 312, frameHeight - 423).
- sortName: JLabel Name ▲ (toggles), bg c35 (#232528) opaque=false, EmptyBorder(2,6,2,2), bounds (10, 44, 292, 18).
- fileList: JList<String>, bg c35 (#232528), FilesCellRenderer, fixed cell height 17, size (292, frameHeight - 495), tooltip rightClick, drag-and-drop via ListFileTransferHandler, Ctrl+A selects all, Backspace/Delete removes selected.
- addToList (drop overlay on fileList): JLabel resources/drop.svg 40 x 40, text Drop files here, vertical text BOTTOM / horizontal CENTER, foreground c120 (120,120,120) = #787878, bg transparent, Font mainFont PLAIN 16, centered; shown only when list empty.
- scrollBar: JScrollPane wrapping fileList, bounds (10, 44+sortName.getHeight(), 292, frameHeight - 495), opaque=false, viewport opaque=false; vertical & horizontal scrollbar bg c35.
- lblFiles: JLabel file count, Color.WHITE, right-aligned, height 16.
- lblFilesEnded: JLabel Terminé / , themeColor (#669ECC), right-aligned, visible=false.
- btnBrowse: JButton Browse..., Font boldFont (Montserrat) PLAIN 12, bounds (10, 19, 113, 21).
- btnEmptyList: JButton Clear, Font boldFont PLAIN 12, bounds (btnBrowse.x+117, 19, 113, 21).
- No Reset button here — btnReset is a global right-column button (Reset.java).

### 3.2 Choose function (ChooseFunction.grpChooseFunction())
- Container: CollapsiblePanel(Choose function, displayIcon=false), null layout, opaque=false, bg c30, bounds (10, grpChooseFiles bottom+4, 312, 78).
- comboFonctions: JComboBox<String[]> (editable), model = functions list, selectedItem "", Font mainFont PLAIN 11, max row count screenHeight/33, bounds (8, 19, 168, 22), ComboBoxRenderer.
- lblFilter: JLabel, RIGHT aligned, Font boldFont PLAIN 13, bounds (164, 21, 60, 16).
- comboFilter: JComboBox<Object> (editable), visible=false, Font mainFont PLAIN 11, max row count 20, bounds (228, 19, 76, 22).
- iconPresets: JLabel resources/presets.svg 15 x 15, tooltip, visible=true, bounds (180, 45, 21, 21).
- btnStart: JButton Start function, Font boldFont PLAIN 12, margin (0,0,0,0), bounds (8, 46, 168, 21); text toggles to Add to queue.
- iconList: JLabel resources/list.svg 15 x 15, visible=false, bounds (180, 46, 21, 21) -> opens render queue.
- btnCancel: JButton Cancel, Font boldFont PLAIN 12, enabled=false initially, bounds (207, 46, 97, 21).

### 3.3 Destination (Destination.grpDestination())
- Container: JTabbedPane(TOP, SCROLL_TAB_LAYOUT), titled border FlatLineBorder(Insets(1,1,1,1), c42, 1, radius 10), Font boldFont PLAIN 11, bounds (12, grpChooseFunction bottom+6, 308, 168).
- Tabs: destination1, destination2, destination3, destinationMail, destinationStream. Each tab is a custom JPanel with paintComponent filling fillRoundRect(0,0,w,h,10,10) in c25 (#191B1E), opaque=false, null layout, Font boldFont PLAIN 12.
- Per destination (1/2/3):
  - caseOpenFolderAtEndN: JCheckBox Open destination at end, Font mainFont PLAIN 12, bounds (6, 23, prefWidth, 23); #1 selected=true, #2/#3 selected=false & enabled=false.
  - caseChangeFolderN: JCheckBox Change, Font mainFont PLAIN 12, bounds (212, 23, 89, 23).
  - lblDestinationN: JTextField (custom paint), editable=false, foreground themeColor (#669ECC), EmptyBorder, Font SansSerif BOLD 13, bg c30, text Same as source, bounds (6, 0, 290, 22). Custom paint draws a disk-usage gradient fill (c30 -> gray (75,75,75), or (150,75,75) when <10% free), drawRoundRect(0,0,w-1,h-1,10,10) border in (75,75,75), path text in themeColor at y=15.
- destinationMail tab: caseSendMail JCheckBox Send a summary email (6, 1, ...), mainFont PLAIN 12; textMail JTextField (6, 24, 290, 21), Font SansSerif (ITALIC 12 placeholder LIGHT_GRAY -> PLAIN 12 Color.WHITE when active).
- destinationStream tab: caseStream Enable streaming, caseLoop Loop checkboxes; textStream JTextField (6, 24, 290, 21).
- mailIcon (mail.svg 18 x 18), streamIcon (stream.svg 18 x 18).
- Options row (mail/stream tabs): casePrefix/txtPrefix, btnExtension (JCheckBox)/txtExtension, caseSubFolder/txtSubFolder, caseDeleteSourceFile (foreground turns red #E64B3C on delete warning).

### 3.4 Progress (Progress.grpProgression())
- Container: CollapsiblePanel(Progress status, displayIcon=false), null layout, opaque=false, bg c30, bounds (10, grpDestination bottom+6, 312, 94), tooltip rightClick.
- lblCurrentEncoding: JLabel No encode is running, CENTER, foreground Color.LIGHT_GRAY, Font SansSerif BOLD 13, bounds (6, 19, 300, 16).
- progressBar: JProgressBar, bounds (6, 42, 300, 14), Font boldFont PLAIN 12, stringPainted=true (FlatLaf: bg c30, foreground themeColor, arc 99, border FlatLineBorder c50 radius 99).
- caseRunInBackground: JCheckBox Work during inactivity, enabled=false, Font mainFont PLAIN 12, bounds (9, 64, prefWidth, 23).
- caseDisplay: JCheckBox Display, enabled=false, Font mainFont PLAIN 12, bounds (215, 64, prefWidth, 23).
- Right-click popup popupProgression with Console menu item.

---

## 4. Right column — collapsible settings sections

All are CollapsiblePanel(title, displayIcon=true) (chevron) except where noted displayIcon=false. Common: null layout, opaque=false, bg c30 (#1E2023), width 312, initially collapsed to height 17 (header band only), expand via UIController.extendSections(grp, maxSize) on click; animation 10px/step unless Settings.btnDisableAnimations.

| Section | Language key | displayIcon | Collapsed bounds (y) | Expanded height | Source |
|---------|-------------|-------------|----------------------|-----------------|--------|
| Image | grpResolution | false | 30 (h 121) | 121 | Scaling.java:60-66 |
| Filter | grpFiltreImage | true | 199 | 122 | ImageFilter.java:41-54 |
| Image sequence | grpSequenceImage | true | 199 | 93 | ImageSequence.java:47-60 |
| Color grading | frameColorImage | true | 258 | 792 | ImageAdjustement.java:48-58 |
| Timecode | grpTimecode | true | 258 | 117 | SetTimecode.java:44-58 |
| Colorimetry | grpColorimetry | true | 199 | 165 | Colorimetry.java:49-64 |
| Corrections | grpCorrections | true | below ImageAdjustement | 25/17+ | Corrections.java:44-67 |
| Transitions | grpTransitions | true | below Corrections | 104 | Transitions.java:53-66 |
| Audio settings | grpAudio | true | 343 (h 47) | up to 241 | SetAudio.java:50-56 |
| Audio (mix/split) | grpAudio | false | 343 (h 162) | 162 | Audio.java:48-54 |
| Cropping | frameCropImage | true | ImageAdjustement.y | varies | Crop.java:64-70 |
| Subtitles | subtitles | true | below Overlay | 131 | Subtitles.java:69-76 |
| Watermark | caseLogo | true | below Subtitles | 113 | Watermark.java:63-78 |
| Overlay | caseAddOverlay | true | below Crop | 278 | Overlay.java:80-90 |
| Advanced features | grpAdvanced | true | 396 | 25/17+ | Advanced.java:56-69 |

Each expanded section grows downward, pushing sections below it; btnReset repositions to last section bottom + 6.

### Section control highlights (exact values found)

Image / Resolution (Scaling): comboResolution JComboBox editable, model = [Source, AI photo 4x/2x, AI video 4x/2x, AI animation 4x/2x, 1:2/1:4/1:8/1:16, 3840:auto ... 50x50], Font mainFont PLAIN 11, bounds (58, 18, 118, 22), max row count 30. lblPad toggle (Pad/Crop/Stretch) custom JLabel, bg c42, opaque, CENTER, Font boldFont PLAIN 11, visible=false.

Audio settings (SetAudio): caseChangeAudioCodec Convert: JCheckBox mainFont PLAIN 12 (7, 16, ...); comboAudioCodec JComboBox enabled=false, max row 20, Font mainFont PLAIN 10, size (80,16); comboAudioBitrate JComboBox, Font mainFont PLAIN 10, size (44,16); lblKbs kb/s; lblAudioMapping JComboBox bg c42, Font mainFont PLAIN 10; lbl48k JComboBox [192k,96k,48k(sel),44.1k,16k,8k], editable=false, enabled=false, size (46,16); caseNormalizeAudio Audio normalization: JCheckBox mainFont PLAIN 12; comboNormalizeAudio JComboBox Font Free Sans PLAIN 10 (literal), enabled=false, sel idx 23, size (82,16); caseEqualizer Equalizer JCheckBox; plus up to 8 audio track rows (language, codec, bitrate, rate combos). Panel x starts at frame.getWidth() (off right edge).

Colorimetry: caseGamma JCheckBox mainFont PLAIN 12 (7, 16, ...); comboGamma [1.8,2.0,2.2,2.4,2.6].
Corrections: caseStabilisation Stabilize image, caseDeflicker Deflicker, each JCheckBox mainFont PLAIN 12, height 23.
Subtitles: caseAddSubtitles JCheckBox caseSubtitles: mainFont PLAIN 12 (8, 16, prefWidth+5, 23), selected=false.

---

## 5. Center — video player + file information

Video player: VideoPlayerUI.player(): black frame loaded first, centered; size computed from maxWidth = frameWidth - 40 - grpChooseFiles.getWidth()*2, height = maxWidth / FFprobe.imageRatio; location centered ((frameWidth - w)/2, frameHeight/2 - h/2) — Main.java:941-946. Finally new VideoPlayerUI() builds the full player UI with play/stop/pause buttons, cut marks, timecode, position/duration labels. noVideoPlayer functions hide it (UIController.changeSections).

File information (FileInformation.grpFileInformation()): Container CollapsiblePanel(frameInformations = File information, displayIcon=true), visible=true, opaque=false, bg c30, bounds (frameWidth - 312 - 12, 30, 312, frameHeight - 30 - statusBarHeight - 10) — right side of player area. labelFileInfo: JLabel noFileInList, CENTER, foreground Color.DARK_GRAY, Font SansSerif BOLD 17, centered vertically. Drag-and-drop via ListFileTransferHandler.

---

## 6. Status bar (StatusBar.statusBar())

- statusBar: JPanel, name statusBar, bg new Color(35,35,40) = #232328, opaque, null layout, MatteBorder(1,0,0,0, new Color(45,45,45)) (top 1px #2D2D2D), bounds (0, frameHeight - 23, extendedWidth, 22) — height 22 at bottom. StatusBar.java:61-67.
- Double as custom resize handle: SE_RESIZE / S_RESIZE cursor at bottom-right corner (within 20px), drag resizes frame via UIController.resizeAll.
- lblBy: JLabel by Paul Pacifico, Font mainFont PLAIN 12, Color.WHITE, bounds (13, 4, prefWidth, 15).
- lblGpuDecoding: GPU decoding: + comboGPUDecoding (default auto), Font mainFont PLAIN 10, bounds x≈750.
- comboSelectedGPU: GPU #0... JComboBox, Font mainFont PLAIN 10, visible=false initially.
- lblRemainingTime, lblElapsedTime: JLabel, Font mainFont PLAIN 12, Color.WHITE.
- lblYears: 2013–2027, RIGHT aligned, Color.WHITE, Font mainFont PLAIN 12, right-aligned at -17 from right edge.
- lblVBR toggle (VBR/CBR/CQ): FlatLineBorder(c42, 1, radius 10), bg c42, CENTER, Font boldFont PLAIN 11.

---

## 7. Color palette (exact, Utils.java)

All defined in Utils.java:116-131 (default theme). loadThemes() (Utils.java:2436) can override themeColor from settings.xml (accentColor); darkenColor = themeColor - 50 per channel (clamped 0-255), highlightColor = themeColor + 25 per channel. FlatLaf FlatDarkLaf setup at Utils.java:2469.

| Name | RGB | Hex | Role / UI mapping | Source |
|------|-----|-----|-------------------|--------|
| themeColor | (102,158,204) | #669ECC | Accent / selected blue; button & combo selection; checkmark; progress bar; slider track value; ended-files label; destination path text | Utils.java:117, UIManager 2508-2512/2546/2560/2619/2628, Destination.java:260 |
| darkenColor | (52,108,154) | #346C9A | themeColor - 50; computed in loadThemes | Utils.java:118, 2471-2475 |
| highlightColor | (129,198,253) | #81C6FD | themeColor + 25; checkbox hover border; slider hover color; focused border | Utils.java:119, 2541, 2627, 2644 |
| c15 | (15,17,20) | #0F1114 | Darkest ramp | Utils.java:120 |
| c20 | (20,22,25) | #141619 | c15+5 | Utils.java:121 |
| c25 | (25,27,30) | #191B1E | Collapsible panel BODY background; panel bg | Utils.java:122, CollapsiblePanel.java:77 |
| c30 | (30,32,35) | #1E2023 | Main panel backgrounds (ChooseFiles, sections, tabs, destination fields bg, scrollbar bg) | Utils.java:123, ChooseFiles.java:91, Progress.java:56 |
| c35 | (35,37,40) | #232528 | File list bg; scrollbar bg | Utils.java:124, ChooseFiles.java:151/286 |
| c42 | (42,44,47) | #2A2C2F | Button bg; combo bg; text field bg; collapsible BORDER; checkbox icon bg; popup bg; table header bg; VBR toggle bg | Utils.java:125, UIManager 2504/2514/2551/2587/2572/2618 |
| c50 | (50,52,55) | #323437 | Button/border color; progress bar border; popup border; component border color | Utils.java:126, UIManager 2499/2502/2577/2622 |
| c60 | (60,62,65) | #3C3E41 | Lighter ramp | Utils.java:127 |
| c120 | (120,120,120) | #787878 | Mid gray; drop.svg icon; check.svg stroke; disabled combo foreground; inactive text foreground | Utils.java:128, UIManager 2517, ChooseFiles.java:270 |
| c225 | (225,225,225) | #E1E1E1 | Light text / most icon fill; button foreground; splash text | Utils.java:129, UIManager 2508, SplashRenderer.java:156 |
| red | (230,75,60) | #E64B3C | Error / record red; caseDeleteSourceFile foreground on warning | Utils.java:130, Destination.java |
| background | (32,33,37) | #202125 | Main window / top panel bg; scrollbar bg | Utils.java:131, Main.java:851, TopBar.java:62 |

### FlatLaf UIManager overrides (Utils.java:2483-2644)

- Component.focusWidth=0, innerFocusWidth=0, Button.innerFocusWidth=0 (no focus rectangles)
- ScrollBar.thumbArc=999, Button.arc=99, CheckBox.arc=8, TextField.arc=15, TextComponent.arc=15, Component.arc=15, PopupMenu.arc=15, ScrollPane.arc=10, TabbedPane.tabArc=10 / cardTabArc=10 / tabSelectionArc=10
- Component.borderColor=c50; Component.disabledBorderColor=c42
- Button.start/endBackground=c42, start/endBorderColor=c50, foreground=c225; disabled bg c42 / border c50
- ComboBox: bg c42, fg c225, selection bg themeColor, popup bg c42, arrow color themeColor, separator c30, selectionArc 15
- MenuItem: bg c42, fg c225, selection bg themeColor, selectionArc 15
- CheckBox: icon border c50 / bg c42 / selected border c50; focused/highlight border highlightColor; selected bg c42; checkmark themeColor; foreground c225; bg transparent (0 alpha); icon focusWidth 0; disabled checkmark (100,100,100)
- TableHeader: fg c225, bg c42; Table: fg c225, selection bg themeColor
- TextField/TextArea/PasswordField/FormattedTextField: fg c225, bg c42, selection bg themeColor, selection fg WHITE, inactive fg c120
- ScrollBar: bg c30, thumb c42, track transparent (0,0,0,0)
- PopupMenu: border line c50, bg c42, corner radius 15
- TabbedPane: tabHeight 22, tabInsets (0,5,0,5), bg c30, selected bg c25, foreground c225, contentSeparatorHeight 0
- ProgressBar: bg c42, fg themeColor, border FlatLineBorder(0,0,0,0, c50, 1, 99) (fully rounded)
- Slider: thumb c225 alpha 50 (hover/pressed alpha 100), thumb size 12x12, track width 7, trackColor (15,15,15) = #0F0F0F, trackValueColor themeColor, hoverColor highlightColor, focusWidth 0, thumbBorderWidth 0
- ColorChooser: bg c30, fg c225
- Component.arrowType=triangle; Component.focusColor=c120; Component.focusedBorderColor=highlightColor

### Additional hard-coded element colors (not in Utils palette)
- Window root border: (45,45,45) = #2D2D2D (Main.java:875)
- Top bar separator band: (35,35,40) = #232328 (TopBar.java:465); status bar bg same (StatusBar.java:63)
- Collapsible title text: (235,235,240) = #EBEBF0 (CollapsiblePanel.java:92)
- lblCurrentEncoding: Color.LIGHT_GRAY (Progress.java:161)
- labelFileInfo: Color.DARK_GRAY (FileInformation.java:72)
- Destination disk-low-space: (150,75,75); normal fill gradient to (75,75,75)

---

## 8. Typography

| Item | Family | Size | Weight/Style | Source |
|------|--------|------|--------------|--------|
| boldFont (default) | Montserrat | — | — | Main.java:111 |
| mainFont (default) | FreeSans | — | — | Main.java:112 |
| Bundled fonts (present in repo, NOT loaded via createFont anywhere — used as logical font names) | FreeSans.ttf, Montserrat.ttf, Magneto.ttf, NotoSansSC.otf | — | — | shutter-encoder-20.6/fonts/ |
| App title Shutter Encoder | Magneto | 17 | PLAIN | TopBar.java:378 |
| Version v20.6 | FreeSans (mainFont) | 12 | PLAIN (hover BOLD) | TopBar.java:~382 |
| Collapsible section titles | Montserrat (boldFont) | 13 | PLAIN | CollapsiblePanel.java:93 |
| Button labels (Browse/Clear/Start/Cancel/Reset) | Montserrat (boldFont) | 12 | PLAIN | ChooseFiles.java:1141, ChooseFunction.java:417/120 |
| Function combo | FreeSans (mainFont) | 11 | PLAIN | ChooseFunction.java:907 |
| Filter label | Montserrat (boldFont) | 13 | PLAIN | ChooseFunction.java:1319 |
| Checkboxes (most) | FreeSans (mainFont) | 12 | PLAIN | ChooseFiles, Destination, Progress |
| Destination path text | SansSerif | 13 | BOLD | Destination.java:262 |
| Destination titled border | Montserrat (boldFont) | 11 | PLAIN | Destination.java:68 |
| Progress bar text / labels | Montserrat (boldFont) / SansSerif | 12 / 13 BOLD | — | Progress.java:135/162 |
| Status bar labels (by Paul Pacifico, years) | FreeSans (mainFont) | 12 | PLAIN | StatusBar.java:164/768 |
| Status bar combos (GPU, etc.) | FreeSans (mainFont) | 10 | PLAIN | StatusBar.java:238/311 |
| Bitrate combos / bitrate size field | FreeSans (mainFont) | 11 | PLAIN | Bitrate.java:172/247 |
| comboNormalizeAudio | Free Sans (literal) | 10 | PLAIN | SetAudio.java:~ |
| Splash text | Montserrat | 12 | PLAIN | SplashRenderer.java:45 |
| File info no file | SansSerif | 17 | BOLD | FileInformation.java:73 |
| lblPad toggle | Montserrat (boldFont) | 11 | PLAIN | Bitrate.java:96 |
| Drop-zone hint | FreeSans (mainFont) | 16 | PLAIN | ChooseFiles.java:272 |
| Language overrides (Utils.java:484-510): zh -> Noto Sans SC Medium (both); ja/ru/uk/ar/ko -> (system default); bg/vi/pl/ro/tr/sl/cs -> FreeSans | | | | |

Note: No createFont/registerFont call exists in the source, so the bundled .ttf/.otf files are referenced only by logical family name; actual rendering depends on those fonts being installed on the host OS (Magneto is a Windows system font). [Needs visual confirmation] which fallback appears if Montserrat/FreeSans are missing.

---

## 9. Iconography

All icons read as XML from ref/. Style: flat, fill-only, no stroke (except where noted), solid fill, minimal geometric shapes, rounded corners where circular. Default fill is #ffffff or rgb(225,225,225) (#E1E1E1 = c225). At runtime (FlatSVGIcon) a ColorFilter brightens x1.1 on hover and darkens x0.9 on press.

| Icon | Style / fill | Size used in code | Where used |
|------|-------------|-------------------|------------|
| settings.svg | Gear/cog, filled #E1E1E1 (c225), viewBox 100x100 | 13x13 | TopBar settings |
| quit.svg | X on red ellipse #cc3333, two white crossing rects, viewBox 512x512 | 15x15 | TopBar quit |
| expand.svg | Diagonal arrows on orange ellipse #d68a18, white, viewBox 500x500 | 15x15 | TopBar fullscreen |
| minimize.svg | Dash on green ellipse #6bb52f, white bar, viewBox 500x500 | 15x15 | TopBar minimize |
| help.svg | Question-mark glyph on blue ellipse #0088cc, white, viewBox 500x500 | 15x15 | TopBar help |
| new.svg | Document/page, white, viewBox 500x500 (+ gray #969696 ellipse) | 15x15 | TopBar new instance |
| presets.svg | Star outline/shape, #E1E1E1 (c225), viewBox 100x100 | 15x15 | ChooseFunction presets |
| list.svg | Three horizontal rounded bars, #E1E1E1 (c225), viewBox 500x500 | 15x15 | ChooseFunction render queue |
| drop.svg | Droplet, fill #787878 (c120), viewBox 1024x1024 | 40x40 | ChooseFiles drop zone |
| lock.svg / unlock.svg | Padlock (closed/open), #E1E1E1 (c225), viewBox 500x500 | 16x16 | Bitrate bitrate lock toggle |
| play.svg | Triangle, #ffffff, viewBox 32x32 | — | Video player play |
| stop.svg | Square, #ffffff, viewBox 32x32 | — | Video player stop |
| pause.svg | Two vertical bars, #ffffff, viewBox 32x32 | — | Video player pause |
| video.svg | Film-strip/video, #ffffff, viewBox -5 -10 110x115 | — | Video function |
| audio.svg | Vertical level bars (varying heights), #ffffff, viewBox -5 -10 110x115 | — | Audio function |
| image.svg | Landscape/sun, #ffffff, viewBox -5 -10 110x115 | — | Image function |
| cut.svg | Scissors, #ffffff, fill-rule evenodd, viewBox 100x100 | — | Cut function |
| add.svg | Plus sign, #ffffff, Inkscape/Sodipodi, viewBox 100x100 | — | Add |
| arrow.svg | Dropdown chevron/caret, #E1E1E1 (c225), viewBox 700x700 | — | Combo dropdowns |
| check.svg | Stroke-only: stroke #787878 (c120), stroke-width 2, round cap/join, fill none, viewBox 24x24 | — | Check marks (differs from fill style) |
| preview.svg | Target/circle, #E1E1E1 (c225) + inner #D8D8D8, viewBox 500x500 | — | Preview |
| screenshot.svg | Camera/corners, #ffffff, viewBox 100x100 | — | Screenshot |
| stream.svg | Two curved stream shapes, #ffffff, viewBox 500x500 | — | Streaming destination |
| volume.svg | Speaker, #ffffff (fill=none stroke), viewBox 24x24 | — | Volume |
| waveform.svg | Waveform polyline, #ffffff, viewBox 24x24 | — | Waveform |
| thumbnails.svg | Grid + dot, #ffffff, viewBox 20x20 | — | Thumbnails |
| file.svg | Document, #ffffff, viewBox -5 -10 110x115 | — | File |
| mail.svg | Envelope, #ffffff, Inkscape, viewBox 100x100 | 18x18 | Mail destination |
| generate.svg | #787878 (c120), viewBox 232x232 | — | Generate |
| vumeter.svg | Vertical meter bars, #ffffff | — | VU meter |
| icon.png / SplashScreen.png | raster (PNG) — not SVG; app icon + splash | 64x64 (about box) | window icon / splash |

Icon fill colors map to the palette: #E1E1E1 = c225, #787878 = c120, #ffffff = near-white (not in c-ramp). The four window-control icons use non-palette ellipse colors (#cc3333, #d68a18, #6bb52f, #0088cc).

[Not fully determined from source] exact pixel placement of every top-bar icon (set via UIController.setButtonsLocation(), not read in detail) and which SVG is used for every function-list entry.

---

## 10. Collapsible-panel appearance (CollapsiblePanel.java)

- JPanel, opaque=false, null layout, CORNER_RADIUS = 12.
- Expanded (height > 17): body fillRoundRect(2, 12, w-4, h-16, 12, 12) in c25 (#191B1E); border drawRoundRect(2, 12, w-4, h-16, 12, 12) in c42 (#2A2C2F). Header band 16px tall starting at y=12.
- Collapsed (height <= 17): body gradient c42 -> c42 alpha 80; border gradient c50 -> c50 alpha 120; effectively a thin header bar.
- Title text: title + space, color (235,235,240) = #EBEBF0 (near-white, not in c-ramp), Font Montserrat (boldFont) PLAIN 13, drawn at x=7, y=9 (expanded) / y=13 (collapsed). Anti-aliasing ON, LCD text LCD_HRGB.
- Chevron (when displayIcon=true): at x = w-18, BasicStroke 2.0f, two diagonal lines forming a caret; drawn in title color #EBEBF0. Expanded: lines from (iconX,7)->(iconX+4,3)->(iconX+8,7); collapsed: inverted. y = 7 (expanded) / 10 (collapsed).
- Sections expand/contract via UIController.extendSections (10 px/step animation, min/collapsed height 17). Expand pushes sections below downward; btnReset repositions to last section bottom + 6. A vertical settingsScrollBar appears when the stack no longer fits.

---

## 11. Other distinguishing traits

- Borders: no OS frame decoration (undecorated); 15px rounded window shape; #2D2D2D matte border on right+bottom; tabbed pane uses FlatLineBorder c42 radius 10; progress bar fully rounded (arc 99) c50 border; VBR toggle FlatLineBorder c42 radius 10; popup corner radius 15; text fields/combos arc 15; buttons arc 99 (pill-like).
- Separators: top bar has a 24px #232328 band with #2D2D2D top/bottom lines; status bar has #2D2D2D top line; h264lines custom panel draws LIGHT_GRAY BasicStroke(1.5f, CAP_ROUND, JOIN_ROUND) connector lines between bitrate controls (Bitrate.java:472-...).
- Group boxes: Destination tabs are c25 roundRect radius 10 panels inside a titled JTabbedPane; collapsible sections use c25 body / c42 border radius 12.
- Padding / spacing: left column x=10; gaps of 4-6px between stacked panels; controls typically y=16/19/21/23 with height 16-23; checkbox height 23; combo height 22; button height 21.
- Selection / hover: FlatLaf Dark look — selection bg = themeColor (#669ECC), selection fg = WHITE; checkbox hover border = highlightColor (#81C6FD); slider hover = highlightColor; button press/darkening via icon color filter x0.9; disabled = c42 bg / c120 fg.
- Drag & drop: file list accepts dropped files (Drop files here overlay); destination panels have right-click rightClick tooltip.
- No focus rectangles (focusWidth=0 everywhere).

---

## 12. Items NOT determinable from source (need visual confirmation later)

1. Exact on-screen pixel placement of TopBar icons and title (computed in UIController.setButtonsLocation() / setTitleLocation(), not read in detail).
2. Whether bundled Montserrat.ttf/FreeSans.ttf/Magneto.ttf/NotoSansSC.otf are actually installed on target machines (source uses logical font names only; no createFont call found). Fallback appearance if missing.
3. Exact rendered size/aspect of icon.png window icon and SplashScreen.png (raster PNGs, not read as images).
4. Precise per-function icon shown next to each function-list entry (function icons may be assigned outside the files read).
5. Exact animation timing/easing of extendSections beyond 10px/step timer.
6. Colors of any element not grepped (e.g., specific labels in Advanced/Corrections/Overlay not individually inspected).
7. The en.properties label for grpDestination and btnStart were not found as standalone keys (start text comes from btnStartFunction); verify final English label strings.

---

Spec basis: Utils.java:116-131 & 2436-2644; Main.java; TopBar.java; StatusBar.java; CollapsiblePanel.java; SplashRenderer.java; ChooseFiles.java; ChooseFunction.java; Destination.java; Progress.java; SetAudio.java; Bitrate.java; Colorimetry.java; Corrections.java; Crop.java; Scaling.java; Overlay.java; Watermark.java; Transitions.java; Subtitles.java; Advanced.java; Reset.java; FileInformation.java; UIController.java (layout/animation); ref/*.svg (read as XML text). Renderer: Java Swing + FlatLaf FlatDarkLaf.
