//! Best-effort, read-only importer for Shutter Encoder's XML .enc presets.
//! Never execute embedded content or silently apply unsupported options.
use crate::model::{HardwareEncoder, Preset, Settings};
use std::{collections::HashMap, fs, io::Read, path::Path};

pub struct ImportResult {
    pub settings: Settings,
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
}

pub fn import_file(path: &Path, base: &Settings) -> Result<ImportResult, String> {
    const MAX_XML_BYTES: u64 = 2_000_000;
    let file = fs::File::open(path).map_err(|e| format!("Cannot open preset: {e}"))?;
    if file.metadata().map_err(|e| format!("Cannot inspect preset: {e}"))?.len() > MAX_XML_BYTES {
        return Err("Preset exceeds 2 MB limit".into());
    }
    // Enforce the size limit while reading, too: the file might change
    // between metadata inspection and consumption.
    let mut bytes = Vec::new();
    file.take(MAX_XML_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("Cannot read preset: {e}"))?;
    if bytes.len() as u64 > MAX_XML_BYTES {
        return Err("Preset exceeds 2 MB limit".into());
    }
    let xml = String::from_utf8(bytes)
        .map_err(|e| format!("Invalid UTF-8 preset text: {e}"))?;
    import_xml(&xml, base)
}

pub fn import_xml(xml: &str, base: &Settings) -> Result<ImportResult, String> {
    if xml.contains("<!DOCTYPE") || xml.contains("<!ENTITY") {
        return Err("XML entity declarations are not supported".into());
    }
    let document = roxmltree::Document::parse(xml).map_err(|e| format!("Invalid .enc XML: {e}"))?;
    let root = document.root_element();
    let is_settings = root.has_tag_name("Settings");
    let is_shutter_export = root.has_tag_name("Shutter")
        && root.children().any(|child| child.has_tag_name("Settings"));
    if !is_settings && !is_shutter_export {
        return Err("Not a Shutter Encoder settings XML document".into());
    }
    let settings_node = if is_settings { root } else {
        root.children().find(|child| child.has_tag_name("Settings"))
            .ok_or("Shutter preset is missing Settings")?
    };
    let mut values = HashMap::new();
    let mut collect_components = |node: &roxmltree::Node| {
        for component in node.descendants().filter(|n| n.has_tag_name("Component")) {
            let child = |name| component.children().find(|c| c.has_tag_name(name))
                .and_then(|c| c.text()).map(str::trim);
            if let (Some(name), Some(value)) = (child("Name"), child("Value")) {
                values.insert(name.to_owned(), value.to_owned());
            }
        }
    };
    collect_components(&settings_node);
    // The watermark path and position are saved in a sibling <Watermark>
    // section under <Shutter>, not inside <Settings>, so read it too when
    // the document uses the Shutter wrapper.
    if !is_settings {
        if let Some(watermark_node) = root.children().find(|child| child.has_tag_name("Watermark")) {
            collect_components(&watermark_node);
        }
    }
    if values.is_empty() { return Err("No Shutter Encoder components found".into()); }
    let get = |key: &str| values.get(key).map(String::as_str);
    let mut settings = base.clone();
    let mut applied = Vec::new();
    let mut skipped = Vec::new();

    // The function must be supported; never misinterpret a different codec
    // as H.264 merely because that happens to be the default.
    let function = get("comboFonctions")
        .ok_or("Preset does not contain a comboFonctions entry")?;
    // Shutter function display strings are localized (en.properties / fr.properties) and
    // can carry spacing, punctuation and case variations. Normalize defensively but keep
    // every alias explicit so an unfamiliar string never silently lands on the wrong codec.
    let preset = match function.trim().to_ascii_lowercase().as_str() {
        // Stream copy / wrapper functions
        "rewrap" => Preset::Rewrap,
        "conform" => Preset::Conform,
        "replace audio" => Preset::ReplaceAudio,
        // Video codecs (display strings confirmed in Shutter Encoder jar + en.properties)
        "h.264" | "h264" => Preset::H264,
        "h.265" | "h265" | "hevc" => Preset::H265,
        "h.266" => Preset::H266,
        "av1" => Preset::Av1,
        "vp8" => Preset::Vp8,
        "vp9" => Preset::Vp9,
        "mpeg-1" => Preset::Mpeg1,
        "mpeg-2" => Preset::Mpeg2,
        "mjpeg" => Preset::Mjpeg,
        "xvid" => Preset::Xvid,
        "wmv" => Preset::Wmv,
        "theora" => Preset::Theora,
        "avc-intra" | "avc-intra 100" => Preset::AvcIntra,
        "xdcam hd422" => Preset::XdcamHd422,
        "xdcam hd 35" => Preset::XdcamHd35,
        "blu-ray" | "bluray" => Preset::Bluray,
        "dvd" => Preset::Dvd,
        "ffv1" => Preset::Ffv1,
        "hap" => Preset::Hap,
        "gopro cineform" | "cineform" => Preset::CineForm,
        "xavc" => Preset::Xavc,
        "xavc long gop" => Preset::XavcLongGop,
        "apple prores" | "prores" => Preset::ProRes,
        "dnxhd" => Preset::Dnxhd,
        "dnxhr" => Preset::Dnxhr,
        "uncompressed" => Preset::Uncompressed,
        // Audio codecs
        "aiff" => Preset::Aiff,
        "ac3" => Preset::Ac3,
        "dolby digital plus" | "eac3" => Preset::Eac3,
        "dolby truehd" | "truehd" => Preset::TrueHd,
        "vorbis" => Preset::Vorbis,
        "flac" => Preset::Flac,
        "wav" => Preset::Wav,
        "mp3" => Preset::Mp3,
        "aac" => Preset::Aac,
        "opus" => Preset::Opus,
        // Shutter's 'Cut without re-encoding' (functionCut): stream-copy trim that
        // can only land on keyframes. Mapped now that Preset::Cut exists (task-1).
        "cut without re-encoding" => Preset::Cut,
        // Deliberately left unmapped: ambiguous AI/online-only functions.
        _ => return Err(format!("Unsupported Shutter Encoder function: {function} (not supported by this build)")),
    };
    settings.preset = preset;
    applied.push(format!("Function: {function}"));
    // ReplaceAudio needs the user to pick a replacement audio file in the app; the
    // function itself imports fine, so flag the manual follow-up rather than failing.
    if matches!(preset, Preset::ReplaceAudio) {
        skipped.push(format!("Replace audio: choose the replacement audio file in the app before encoding"));
    }
    // Legacy components store UI display strings. Keep only values we can
    // confidently translate and report the remainder to the user.
    if let Some(accel) = get("comboAccel") {
        let lower = accel.to_ascii_lowercase();
        let mapped = if lower.contains("nvidia") { Some(HardwareEncoder::Nvenc) }
            else if lower.contains("amd") { Some(HardwareEncoder::Amf) }
            else if lower.contains("intel") { Some(HardwareEncoder::Qsv) }
            else if lower.contains("videotoolbox") { Some(HardwareEncoder::VideoToolbox) }
            else if ["none", "aucune", "software", "cpu"].iter().any(|s| lower.contains(s)) {
                Some(HardwareEncoder::Software)
            } else { None };
        if let Some(hw) = mapped {
            if hw == HardwareEncoder::Software || hw.codec(preset).is_some() {
                settings.hardware_encoder = hw;
                applied.push(format!("Hardware: {accel}"));
            } else { skipped.push(format!("Hardware {accel} is incompatible with {function}")); }
        } else { skipped.push(format!("Unrecognized hardware choice: {accel}")); }
    }
    if get("caseNormalizeAudio") == Some("true") {
        let target = get("comboNormalizeAudio").map(str::trim);
        let parsed_target = target.and_then(|raw| {
            let normalized = raw.to_ascii_uppercase();
            normalized.strip_suffix(" LUFS")
                .and_then(|number| number.trim().parse::<i8>().ok())
        });
        if (preset.video() || preset.audio_only())
            && parsed_target.is_some_and(|value| (-31..=-5).contains(&value)) {
            let lufs = parsed_target.unwrap_or(-16);
            settings.normalize_audio = true;
            settings.normalization_target_lufs = lufs;
            applied.push(format!("Audio normalization ({lufs} LUFS)"));
        } else {
            skipped.push(format!("Audio normalization target requires manual review: {}",
                target.unwrap_or("unspecified")));
        }
    }
    if let Some(value) = get("caseFastStart") {
        if matches!(preset, Preset::H264 | Preset::H265) {
            settings.faststart = value == "true";
            applied.push("MP4 faststart".into());
        }
    }
    if get("caseGOP") == Some("true") {
        if let Some(value) = get("gopSize") {
            match value.parse::<u16>() {
                Ok(n) if (1..=1000).contains(&n) && preset.video() => {
                    settings.keyframe_interval = n;
                    applied.push("GOP length".into());
                }
                _ => skipped.push(format!("Unsupported GOP length: {value}")),
            }
        }
    }
    if preset.video() && !matches!(preset, Preset::ProRes | Preset::Dnxhr) {
        if let Some(value) = get("debitVideo") {
            if let Ok(kbps) = value.replace(' ', "").parse::<u32>() {
                if (100..=100_000).contains(&kbps) {
                    settings.use_video_bitrate = true;
                    settings.video_bitrate_kbps = kbps;
                    applied.push("Target video bitrate".into());
                } else { skipped.push(format!("Video bitrate out of range: {value}")); }
            } else if value != "auto" {
                skipped.push(format!("Video bitrate mode not translated: {value}"));
            }
        }
        if settings.use_video_bitrate {
            if let Some(value) = get("maximumBitrate") {
                if let Ok(kbps) = value.replace(' ', "").parse::<u32>() {
                    if (settings.video_bitrate_kbps..=200_000).contains(&kbps) {
                        settings.max_video_bitrate_kbps = kbps;
                        applied.push("Peak video bitrate".into());
                    } else { skipped.push(format!("Peak bitrate incompatible with target: {value}")); }
                } else if value != "auto" {
                    skipped.push(format!("Peak bitrate not translated: {value}"));
                }
            }
        }
        if get("case2pass") == Some("true") {
            let supported = matches!(preset, Preset::H264 | Preset::H265 | Preset::Vp9)
                && settings.hardware_encoder == HardwareEncoder::Software
                && settings.use_video_bitrate;
            if supported {
                settings.two_pass = true;
                applied.push("Two-pass target bitrate".into());
            } else { skipped.push("Two-pass (unsupported with imported codec/mode)".into()); }
        }
    }
    if let Some(value) = get("debitAudio").or_else(|| get("comboAudioBitrate")) {
        let digits = value.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("");
        if let Ok(kbps) = digits.parse::<u16>() {
            if (32..=512).contains(&kbps) {
                settings.audio_bitrate_kbps = kbps;
                applied.push("Audio bitrate".into());
            } else { skipped.push(format!("Unsupported audio bitrate: {value}")); }
        }
    }
    // The legacy UI stores codec overrides separately from the function.
    // Never quietly load a different audio encoder than the saved choice.
    if get("caseChangeAudioCodec") == Some("true") {
        if let Some(codec) = get("comboAudioCodec") {
            skipped.push(format!("Custom audio codec override requires manual review: {codec}"));
        } else {
            skipped.push("Custom audio codec override requires manual review".into());
        }
    }
    // Shutter's conform-FPS option is opt-in. Its fractional rates (e.g.
    // 23,98 and 29,97) cannot be represented by our integer FPS setting.
    // Never round them silently to a different cadence.
    if get("caseConform") == Some("true") {
        if !preset.video() {
            skipped.push("Frame-rate conform is unavailable for this function".into());
        } else if let Some(value) = get("comboFPS") {
            match value.trim() {
                "23,98" | "23.98" => {
                    settings.frame_rate = 0;
                    settings.frame_rate_numerator = 24_000;
                    settings.frame_rate_denominator = 1001;
                    applied.push("Conform frame rate: 24000/1001 FPS".into());
                }
                "29,97" | "29.97" => {
                    settings.frame_rate = 0;
                    settings.frame_rate_numerator = 30_000;
                    settings.frame_rate_denominator = 1001;
                    applied.push("Conform frame rate: 30000/1001 FPS".into());
                }
                "59,94" | "59.94" => {
                    settings.frame_rate = 0;
                    settings.frame_rate_numerator = 60_000;
                    settings.frame_rate_denominator = 1001;
                    applied.push("Conform frame rate: 60000/1001 FPS".into());
                }
                raw => match raw.parse::<u16>() {
                    Ok(fps) if (1..=240).contains(&fps) => {
                        settings.frame_rate = fps;
                        settings.frame_rate_numerator = 0;
                        settings.frame_rate_denominator = 1;
                        applied.push(format!("Conform frame rate: {fps} FPS"));
                    }
                    _ => skipped.push(format!("Unsupported conform FPS: {value}")),
                }
            }
        } else {
            skipped.push("Conform FPS enabled without a stored frame rate".into());
        }
    }
    // Legacy audio offsets are signed frame counts, not milliseconds.
    // Only translate when the preset supplies an explicit frame timebase.
    if get("caseAudioOffset") == Some("true") {
        let fps = if settings.frame_rate_numerator > 0 && settings.frame_rate_denominator > 0 {
            settings.frame_rate_numerator as f64 / settings.frame_rate_denominator as f64
        } else { settings.frame_rate as f64 };
        let frames = get("txtAudioOffset").and_then(|s| s.trim().parse::<i32>().ok());
        if let Some(frames) = frames {
            let seconds = frames as f64 / fps;
            if fps > 0.0 && seconds.is_finite() && seconds.abs() <= 600.0 {
                settings.audio_offset_seconds = seconds as f32;
                applied.push(format!("Audio offset: {frames} frames"));
            } else {
                skipped.push("caseAudioOffset: Audio offset requires a compatible conform frame rate".into());
            }
        } else {
            skipped.push("caseAudioOffset: Audio offset is missing a valid frame count".into());
        }
    }
    // Shutter's "caseSampleRate" specifically forces 48 kHz (lbl48k),
    // unlike the per-track routing selectors.
    if get("caseSampleRate") == Some("true") && (preset.video() || preset.audio_only()) {
        settings.audio_sample_rate = 48_000;
        applied.push("Force audio sample rate to 48 kHz".into());
    }
    // Explicitly map supported stream-copy functions.
    // "Rewrap" is container-dependent and cannot be inferred without a
    // saved output container; avoid guessing.
    if get("caseForcerProgressif") == Some("true") {
        skipped.push("Force progressive scan: no equivalent output-field-order control".into());
    }
    // Audio mapping is per-channel in Shutter. Arbitrary mixes are not
    // equivalent to selecting a single FFmpeg audio stream.
    // Rotation and horizontal mirroring have direct FFmpeg equivalents.
    if preset.video() {
        if get("caseRotate") == Some("true") {
            match get("comboRotate") {
                Some("0") => { settings.rotate_degrees = 0; applied.push("Rotation: 0°".into()); }
                Some("90") => { settings.rotate_degrees = 90; applied.push("Rotation: 90°".into()); }
                Some("-90") => { settings.rotate_degrees = 270; applied.push("Rotation: -90°".into()); }
                Some("180") => { settings.rotate_degrees = 180; applied.push("Rotation: 180°".into()); }
                Some(v) => skipped.push(format!("Unrecognized rotation: {v}")),
                None => skipped.push("Rotation enabled without angle".into()),
            }
        }
        if get("caseMiror") == Some("true") {
            settings.flip_horizontal = true;
            applied.push("Horizontal mirror".into());
        }
    }
    // Shutter stores fade durations as frame counts, while our FFmpeg
    // controls use seconds. Translate only with a known integer conform FPS.
    for (enabled, duration_key, is_audio) in [
        ("caseAudioFadeIn", "spinnerAudioFadeIn", true),
        ("caseVideoFadeIn", "spinnerVideoFadeIn", false),
    ] {
        if get(enabled) != Some("true") { continue; }
        if !preset.video() && !(is_audio && preset.audio_only()) {
            skipped.push(format!("{enabled}: incompatible with selected output"));
            continue;
        }
        let frames = get(duration_key).and_then(|s| s.parse::<u32>().ok());
        let fps = if settings.frame_rate_numerator > 0 && settings.frame_rate_denominator > 0 {
            settings.frame_rate_numerator as f32 / settings.frame_rate_denominator as f32
        } else { settings.frame_rate as f32 };
        if let Some(frames) = frames {
            if frames > 0 && fps > 0.0 && (frames as f32 / fps) <= 600.0 {
                let seconds = frames as f32 / fps;
                if is_audio { settings.audio_fade_in_seconds = seconds; }
                else { settings.video_fade_in_seconds = seconds; }
                applied.push(format!("{enabled}: {frames} frames at {fps} FPS"));
                continue;
            }
        }
        skipped.push(format!("{enabled}: cannot convert frame duration without supported conform FPS"));
    }
    // Fade-outs need a known output duration; Shutter keeps the end position
    // in its own trim UI, which is not yet translated. Never apply a fade
    // at the beginning in place of a requested fade-out.
    for (control, spinner) in [
        ("caseAudioFadeOut", "spinnerAudioFadeOut"),
        ("caseVideoFadeOut", "spinnerVideoFadeOut"),
    ] {
        if get(control) == Some("true") {
            let frames = get(spinner).unwrap_or("unknown");
            skipped.push(format!("{control}: fade-out of {frames} frames needs a mapped trim end"));
        }
    }
    // Shutter Encoder's QMax checkbox controls quantizer constraints;
    // it is NOT an encoding-speed preset. Never substitute a speed setting.
    if get("caseQMax") == Some("true") && preset.video() {
        skipped.push("QMax quantizer constraints (not equivalent to encoder speed)".into());
    }
    if get("caseLimiter") == Some("true") {
        if preset.video() {
            settings.broadcast_video_limiter = true;
            applied.push("Broadcast legal-range video limiter".into());
        } else {
            skipped.push("Video limiter requires a video encoding function".into());
        }
    }
    // Shutter stores these four effects as an enabled JCheckBox and a JSlider.
    // Match its FFmpeg expressions, not unrelated Rust controls such as the
    // generic HQDN3D denoiser or unsharp checkbox.
    for (checkbox, slider, low, high, kind) in [
        ("caseDetails", "sliderDetails", -10, 10, 0u8),
        ("caseAddGrain", "sliderAddGrain", 0, 100, 1),
        ("caseDenoise", "sliderDenoise", 0, 10, 2),
        ("caseSmoothExposure", "sliderSmoothExposure", 0, 100, 3),
    ] {
        if get(checkbox) != Some("true") { continue; }
        if !preset.video() {
            skipped.push(format!("{checkbox} requires video re-encoding"));
            continue;
        }
        match get(slider).and_then(|v| v.parse::<i32>().ok()) {
            Some(value) if (low..=high).contains(&value) => {
                if value == 0 {
                    applied.push(format!("{checkbox}: zero strength (no effect)"));
                    continue;
                }
                match kind {
                    0 => settings.video_detail_amount = value as i8,
                    1 => settings.video_grain_amount = value as u8,
                    2 => settings.video_nlmeans_strength = value as u8,
                    _ => settings.video_deflicker_amount = value as u8,
                }
                applied.push(format!("{checkbox}: {value}"));
            }
            _ => skipped.push(format!("{checkbox}: missing or out-of-range {slider}")),
        }
    }
    if get("caseForcerDesentrelacement") == Some("true") && preset.video() {
        settings.deinterlace = true;
        applied.push("Deinterlacing".into());
    }
    // Per-channel exports run through the dedicated Split audio function;
    // the queue expands channels per file, so a saved preset cannot freeze it.
    if get("caseSplitAudio") == Some("true") {
        skipped.push("caseSplitAudio: queue files with the Split audio function".into());
    }
    // Per-channel Shutter mixage maps to the pan-based channel gains, but the
    // legacy XML stores no per-channel slider values we can trust blindly.
    if get("caseMixAudio") == Some("true") {
        skipped.push("caseMixAudio: set Channel remix gains manually".into());
    }
    // Shutter's thread count maps directly to FFmpeg's -threads; 0 means
    // automatic. The value is clamped to u8, matching our Settings type.
    if let Some(value) = get("txtThreads") {
        match value.trim().parse::<u32>() {
            Ok(n) if n <= u8::MAX as u32 => {
                settings.encoder_threads = n as u8;
                applied.push(format!("Encoder threads: {n}"));
            }
            _ => skipped.push(format!("Unsupported thread count: {value}")),
        }
    }
    // Shutter's watermark: the checkbox gates the feature; the image path and
    // 9-position grid are stored in the sibling <Watermark> section, while
    // size (percent) and opacity (1-100) are saved under <Settings>.
    // All map 1:1 to Rust's watermark fields.
    if get("caseAddWatermark") == Some("true") {
        if let Some(path) = get("watermarkFile") {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                settings.watermark_path = trimmed.to_owned();
                applied.push(format!("Watermark path: {trimmed}"));
            } else {
                skipped.push("Watermark enabled but no image path saved".into());
            }
        }
        if let Some(pos) = get("watermarkPreset") {
            let position = match pos.trim() {
                "watermarkTopLeft" => Some(0),
                "watermarkTop" => Some(1),
                "watermarkTopRight" => Some(2),
                "watermarkLeft" => Some(3),
                "watermarkCenter" => Some(4),
                "watermarkRight" => Some(5),
                "watermarkBottomLeft" => Some(6),
                "watermarkBottom" => Some(7),
                "watermarkBottomRight" => Some(8),
                other => {
                    skipped.push(format!("Unrecognized watermark position: {other}"));
                    None
                }
            };
            if let Some(p) = position {
                settings.watermark_position = p;
                applied.push(format!("Watermark position: {p}"));
            }
        }
    }
    if let Some(value) = get("textWatermarkSize") {
        match value.trim().parse::<u8>() {
            Ok(pct) if (1..=100).contains(&pct) => {
                settings.watermark_scale_percent = pct;
                applied.push(format!("Watermark scale: {pct}%"));
            }
            _ => skipped.push(format!("Unsupported watermark scale: {value}")),
        }
    }
    if let Some(value) = get("textWatermarkOpacity") {
        match value.trim().parse::<u8>() {
            Ok(pct) if (1..=100).contains(&pct) => {
                settings.watermark_opacity = pct;
                applied.push(format!("Watermark opacity: {pct}%"));
            }
            _ => skipped.push(format!("Unsupported watermark opacity: {value}")),
        }
    }
    // Catch additional non-checkbox features that are explicitly enabled but
    // have no equivalent yet. Saved Swing snapshots include disabled controls
    // and selected UI defaults; only active values should trigger warnings.
    const UNSUPPORTED_ACTIVE_OPTIONS: &[&str] = &[
        "caseConvertAudioFramerate", "caseForceTune",
        "caseForceLevel", "caseForceOutput", "caseForcePreset",
        "caseForceQuality", "caseForceSpeed", "caseForcerEntrelacement",
        "caseForcerInversion", "caseForcerDAR", "caseSequenceFPS",
        "caseGamma", "caseColormatrix", "caseColorspace",
        "caseLUTs", "caseEnableCrop",
    ];
    for name in UNSUPPORTED_ACTIVE_OPTIONS {
        if get(name) == Some("true") {
            skipped.push(format!("Unsupported enabled Shutter option: {name}"));
        }
    }
    // The generic XML audit must not repeat a warning that a specialist
    // converter already emitted. Deduplicate diagnostics at the end as well.
    const MAPPED_CHECKBOXES: &[&str] = &[
        "caseNormalizeAudio", "caseFastStart", "caseGOP", "case2pass",
        "caseQMax", "caseForcerDesentrelacement", "caseConform", "caseSampleRate",
        "caseRotate", "caseMiror", "caseChangeAudioCodec", "caseAudioOffset",
        "caseVideoFadeIn", "caseAudioFadeIn", "caseVideoFadeOut", "caseAudioFadeOut",
        "caseLimiter", "caseDetails", "caseAddGrain",
        "caseDenoise", "caseSmoothExposure", "caseMixAudio", "caseSplitAudio", "caseAddWatermark",
    ];
    for component in settings_node.descendants().filter(|n| n.has_tag_name("Component")) {
        let child = |tag| component.children().find(|c| c.has_tag_name(tag))
            .and_then(|c| c.text()).map(str::trim);
        if child("Type") == Some("JCheckBox") && child("Value") == Some("true") {
            if let Some(name) = child("Name") {
                if !MAPPED_CHECKBOXES.contains(&name)
                    && !UNSUPPORTED_ACTIVE_OPTIONS.contains(&name) {
                    skipped.push(format!("Unmapped enabled setting: {name}"));
                }
            }
        }
    }
    // Prevent combinations that Rust Encoder cannot run.
    if settings.hardware_encoder == HardwareEncoder::VideoToolbox {
        settings.use_video_bitrate = true;
    }
    if matches!(preset, Preset::ProRes | Preset::Dnxhr) {
        settings.use_video_bitrate = false;
        settings.max_video_bitrate_kbps = 0;
    }
    crate::encode::validate_options(&settings.encode_options())
        .map_err(|e| format!("Imported settings are incompatible: {e}"))?;
    skipped.sort();
    skipped.dedup();
    Ok(ImportResult { settings, applied, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_known_xml_components_without_overwriting_base_paths() {
        let xml = r#"<Settings><Component><Type>JComboBox</Type><Name>comboFonctions</Name><Value>H.265</Value></Component><Component><Name>caseGOP</Name><Value>true</Value></Component><Component><Name>gopSize</Name><Value>60</Value></Component><Component><Name>comboAudioBitrate</Name><Value>192 kb/s</Value></Component></Settings>"#;
        let mut base = Settings::default();
        base.output_dir = "my-output-folder".into();
        let result = import_xml(xml, &base).unwrap();
        assert_eq!(result.settings.preset, Preset::H265);
        assert_eq!(result.settings.keyframe_interval, 60);
        assert_eq!(result.settings.audio_bitrate_kbps, 192);
        assert_eq!(result.settings.output_dir, "my-output-folder");
    }
    #[test]
    fn imports_numeric_bitrate_and_two_pass_from_legacy_controls() {
        let xml = r#"<Settings>
          <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Name>debitVideo</Name><Value>5000</Value></Component>
          <Component><Name>maximumBitrate</Name><Value>8000</Value></Component>
          <Component><Name>case2pass</Name><Value>true</Value></Component>
        </Settings>"#;
        let parsed = import_xml(xml, &Settings::default()).unwrap();
        assert!(parsed.settings.use_video_bitrate);
        assert_eq!(parsed.settings.video_bitrate_kbps, 5000);
        assert_eq!(parsed.settings.max_video_bitrate_kbps, 8000);
        assert!(parsed.settings.two_pass);
    }
    #[test]
    fn maps_audio_bitrate_and_deinterlacing_from_actual_legacy_controls() {
        let xml = r#"<Settings>
          <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Name>debitAudio</Name><Value>256</Value></Component>
          <Component><Name>caseForcerDesentrelacement</Name><Value>true</Value></Component>
        </Settings>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.audio_bitrate_kbps, 256);
        assert!(result.settings.deinterlace);
    }
    #[test]
    fn conform_fps_imports_only_exact_integer_rates() {
        let xml = |fps: &str| format!(
            "<Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component><Component><Name>caseConform</Name><Value>true</Value></Component><Component><Name>comboFPS</Name><Value>{fps}</Value></Component></Settings>");
        let integer = import_xml(&xml("60"), &Settings::default()).unwrap();
        assert_eq!(integer.settings.frame_rate, 60);
        let fractional = import_xml(&xml("59,94"), &Settings::default()).unwrap();
        assert_eq!(fractional.settings.frame_rate_numerator, 60_000);
        assert_eq!(fractional.settings.frame_rate_denominator, 1001);
        let disabled = xml("30").replace("<Value>true</Value>", "<Value>false</Value>");
        let no_conform = import_xml(&disabled, &Settings::default()).unwrap();
        assert_eq!(no_conform.settings.frame_rate, 0);
    }
    #[test]
    fn qmax_does_not_change_encoder_speed() {
        let xml = r#"<Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>caseQMax</Name><Value>true</Value></Component>
        </Settings>"#;
        let imported = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(imported.settings.encoder_speed, Settings::default().encoder_speed);
        assert!(imported.skipped.iter().any(|item| item.contains("QMax")));
    }
    #[test]
    fn reports_unmapped_enabled_checkboxes_but_not_disabled_ones() {
        let xml = r#"<Settings>
          <Component><Type>JComboBox</Type><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseWatermark</Name><Value>true</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseUnrelated</Name><Value>false</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseFastStart</Name><Value>true</Value></Component>
        </Settings>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert!(result.skipped.iter().any(|s| s.contains("caseWatermark")));
        assert!(!result.skipped.iter().any(|s| s.contains("caseUnrelated")));
        assert!(!result.skipped.iter().any(|s| s.contains("caseFastStart")));
    }
    #[test]
    fn accepts_native_shutter_xml_wrapper() {
        let xml = "<Shutter><Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component></Settings></Shutter>";
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.preset, Preset::H264);
    }
    #[test]
    fn rejects_unrelated_xml_even_with_spoofed_component_names() {
        let xml = "<Unrelated><Component><Name>comboFonctions</Name><Value>H.264</Value></Component></Unrelated>";
        assert!(import_xml(xml, &Settings::default()).is_err());
    }
    #[test]
    fn warns_about_unsupported_active_audio_and_video_controls() {
        let xml = r#"<Shutter><Settings>
          <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Name>caseAudioOffset</Name><Value>true</Value></Component>
          <Component><Name>caseVideoFadeIn</Name><Value>true</Value></Component>
          <Component><Name>caseAudioFadeOut</Name><Value>false</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert!(result.skipped.iter().any(|item| item.contains("caseAudioOffset")));
        assert!(result.skipped.iter().any(|item| item.contains("caseVideoFadeIn")));
        assert!(!result.skipped.iter().any(|item| item.contains("caseAudioFadeOut")));
    }
    #[test]
    fn imports_forced_48khz_audio_rate_only_when_enabled() {
        let xml = |enabled: bool| format!(
            "<Shutter><Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component><Component><Type>JCheckBox</Type><Name>caseSampleRate</Name><Value>{enabled}</Value></Component></Settings></Shutter>");
        let active = import_xml(&xml(true), &Settings::default()).unwrap();
        assert_eq!(active.settings.audio_sample_rate, 48_000);
        assert!(!active.skipped.iter().any(|s| s.contains("caseSampleRate")));
        let inactive = import_xml(&xml(false), &Settings::default()).unwrap();
        assert_eq!(inactive.settings.audio_sample_rate, 0);
    }
    #[test]
    fn translates_shutter_rotation_and_mirror() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseRotate</Name><Value>true</Value></Component>
            <Component><Name>comboRotate</Name><Value>-90</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseMiror</Name><Value>true</Value></Component>
        </Settings></Shutter>"#;
        let imported = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(imported.settings.rotate_degrees, 270);
        assert!(imported.settings.flip_horizontal);
        assert!(!imported.skipped.iter().any(|v| v.contains("caseRotate") || v.contains("caseMiror")));
    }
    #[test]
    fn reports_custom_audio_codec_override_instead_of_guessing() {
        let xml = r#"<Shutter><Settings>
          <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseChangeAudioCodec</Name><Value>true</Value></Component>
          <Component><Name>comboAudioCodec</Name><Value>AC3</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert!(result.skipped.iter().any(|s| s.contains("AC3")));
    }
    #[test]
    fn flags_active_filters_not_yet_equivalent_to_shutter() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>caseDenoise</Name><Value>true</Value></Component>
            <Component><Name>caseLUTs</Name><Value>true</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert!(result.skipped.iter().any(|s| s.contains("caseDenoise")));
        assert!(result.skipped.iter().any(|s| s.contains("caseLUTs")));
    }
    #[test]
    fn converts_frame_based_fade_ins_only_with_known_conform_rate() {
        let xml = |conform: bool| format!(
            "<Shutter><Settings>
              <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
              <Component><Name>caseConform</Name><Value>{conform}</Value></Component>
              <Component><Name>comboFPS</Name><Value>25</Value></Component>
              <Component><Name>caseVideoFadeIn</Name><Value>true</Value></Component>
              <Component><Name>spinnerVideoFadeIn</Name><Value>50</Value></Component>
              <Component><Name>caseAudioFadeIn</Name><Value>true</Value></Component>
              <Component><Name>spinnerAudioFadeIn</Name><Value>25</Value></Component>
            </Settings></Shutter>");
        let mapped = import_xml(&xml(true), &Settings::default()).unwrap();
        assert_eq!(mapped.settings.video_fade_in_seconds, 2.0);
        assert_eq!(mapped.settings.audio_fade_in_seconds, 1.0);
        let skipped = import_xml(&xml(false), &Settings::default()).unwrap();
        assert_eq!(skipped.settings.video_fade_in_seconds, 0.0);
        assert!(skipped.skipped.iter().any(|s| s.contains("caseVideoFadeIn")));
    }
    #[test]
    fn reports_each_unmapped_active_checkbox_once() {
        let xml = r#"<Shutter><Settings>
          <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseMixAudio</Name><Value>true</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseCustomUnknown</Name><Value>true</Value></Component>
          <Component><Type>JCheckBox</Type><Name>caseCustomUnknown</Name><Value>true</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.skipped.iter().filter(|s| s.contains("caseMixAudio")).count(), 1);
        assert_eq!(result.skipped.iter().filter(|s| s.contains("caseCustomUnknown")).count(), 1);
    }
    #[test]
    fn ignores_components_outside_the_settings_section() {
        let xml = r#"<Shutter>
          <Other><Component><Name>comboFonctions</Name><Value>H.265</Value></Component></Other>
          <Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component></Settings>
        </Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.preset, Preset::H264);
    }
    #[test]
    fn preserves_normalization_targets_instead_of_substituting_sixteen_lufs() {
        let xml = |target: &str| format!(
            "<Shutter><Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component><Component><Name>caseNormalizeAudio</Name><Value>true</Value></Component><Component><Name>comboNormalizeAudio</Name><Value>{target}</Value></Component></Settings></Shutter>");
        let supported = import_xml(&xml("-16 LUFS"), &Settings::default()).unwrap();
        assert!(supported.settings.normalize_audio);
        let different = import_xml(&xml("-23 LUFS"), &Settings::default()).unwrap();
        assert!(different.settings.normalize_audio);
        assert_eq!(different.settings.normalization_target_lufs, -23);
    }
    #[test]
    fn audio_offset_converts_signed_frames_only_with_frame_rate() {
        let xml = |conform: bool| format!(
            "<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>caseConform</Name><Value>{conform}</Value></Component>
            <Component><Name>comboFPS</Name><Value>25</Value></Component>
            <Component><Name>caseAudioOffset</Name><Value>true</Value></Component>
            <Component><Name>txtAudioOffset</Name><Value>-50</Value></Component>
            </Settings></Shutter>");
        let mapped = import_xml(&xml(true), &Settings::default()).unwrap();
        assert_eq!(mapped.settings.audio_offset_seconds, -2.0);
        let unknown = import_xml(&xml(false), &Settings::default()).unwrap();
        assert_eq!(unknown.settings.audio_offset_seconds, 0.0);
        assert!(unknown.skipped.iter().any(|s| s.contains("Audio offset")));
    }
    #[test]
    fn does_not_confuse_shutter_video_limiter_with_audio_limiter() {
        let xml = r#"<Shutter><Settings>
           <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
           <Component><Type>JCheckBox</Type><Name>caseLimiter</Name><Value>true</Value></Component>
        </Settings></Shutter>"#;
        let imported = import_xml(xml, &Settings::default()).unwrap();
        assert!(imported.settings.broadcast_video_limiter);
        assert!(imported.applied.iter().any(|s| s.contains("limiter")));
    }
    #[test]
    fn imports_four_shutter_video_effect_sliders_without_guessing() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.265</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseDetails</Name><Value>true</Value></Component>
            <Component><Name>sliderDetails</Name><Value>-6</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseAddGrain</Name><Value>true</Value></Component>
            <Component><Name>sliderAddGrain</Name><Value>50</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseDenoise</Name><Value>true</Value></Component>
            <Component><Name>sliderDenoise</Name><Value>8</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseSmoothExposure</Name><Value>true</Value></Component>
            <Component><Name>sliderSmoothExposure</Name><Value>40</Value></Component>
        </Settings></Shutter>"#;
        let imported = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(imported.settings.video_detail_amount, -6);
        assert_eq!(imported.settings.video_grain_amount, 50);
        assert_eq!(imported.settings.video_nlmeans_strength, 8);
        assert_eq!(imported.settings.video_deflicker_amount, 40);
        assert!(!imported.skipped.iter().any(|v| v.contains("caseDenoise")));
    }

    #[test]
    fn rejects_invalid_shutter_filter_sliders_without_applying() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>caseDetails</Name><Value>true</Value></Component>
            <Component><Name>sliderDetails</Name><Value>100</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.video_detail_amount, 0);
        assert!(result.skipped.iter().any(|s| s.contains("sliderDetails")));
    }
    #[test]
    fn refuses_unknown_function_and_entity_declaration() {
        let xml = "<Settings><Component><Name>comboFonctions</Name><Value>Web video</Value></Component></Settings>";
        assert!(import_xml(xml, &Settings::default()).is_err());
        assert!(import_xml("<!DOCTYPE a [<!ENTITY x SYSTEM 'file:///tmp/x'>]><a/>", &Settings::default()).is_err());
    }

    #[test]
    fn maps_shutter_thread_count_to_encoder_threads() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>txtThreads</Name><Value>8</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.encoder_threads, 8);
        assert!(result.applied.iter().any(|s| s.contains("Encoder threads: 8")));
    }

    #[test]
    fn accepts_zero_thread_count_as_automatic() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>txtThreads</Name><Value>0</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.encoder_threads, 0);
    }

    #[test]
    fn rejects_out_of_range_thread_count() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Name>txtThreads</Name><Value>999</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.encoder_threads, 0);
        assert!(result.skipped.iter().any(|s| s.contains("Unsupported thread count")));
    }

    #[test]
    fn accepts_normalization_targets_within_supported_range() {
        let xml = |target: &str| format!(
            "<Shutter><Settings><Component><Name>comboFonctions</Name><Value>H.264</Value></Component><Component><Name>caseNormalizeAudio</Name><Value>true</Value></Component><Component><Name>comboNormalizeAudio</Name><Value>{target}</Value></Component></Settings></Shutter>");
        // Java's UI low edge (-30 LUFS) is within the supported range.
        let low = import_xml(&xml("-30 LUFS"), &Settings::default()).unwrap();
        assert!(low.settings.normalize_audio);
        assert_eq!(low.settings.normalization_target_lufs, -30);
        // Rust's supported high edge (-5 LUFS).
        let high = import_xml(&xml("-5 LUFS"), &Settings::default()).unwrap();
        assert!(high.settings.normalize_audio);
        assert_eq!(high.settings.normalization_target_lufs, -5);
    }

    #[test]
    fn imports_a_full_preset_with_many_mapped_settings() {
        let xml = r#"<Shutter><Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseFastStart</Name><Value>true</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseGOP</Name><Value>true</Value></Component>
            <Component><Name>gopSize</Name><Value>48</Value></Component>
            <Component><Name>debitVideo</Name><Value>2500</Value></Component>
            <Component><Name>maximumBitrate</Name><Value>4000</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseNormalizeAudio</Name><Value>true</Value></Component>
            <Component><Name>comboNormalizeAudio</Name><Value>-16 LUFS</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseMiror</Name><Value>true</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseRotate</Name><Value>true</Value></Component>
            <Component><Name>comboRotate</Name><Value>90</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseForcerDesentrelacement</Name><Value>true</Value></Component>
            <Component><Name>txtThreads</Name><Value>4</Value></Component>
        </Settings></Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.preset, Preset::H264);
        assert!(result.settings.faststart);
        assert_eq!(result.settings.keyframe_interval, 48);
        assert!(result.settings.use_video_bitrate);
        assert_eq!(result.settings.video_bitrate_kbps, 2500);
        assert_eq!(result.settings.max_video_bitrate_kbps, 4000);
        assert!(result.settings.normalize_audio);
        assert_eq!(result.settings.normalization_target_lufs, -16);
        assert!(result.settings.flip_horizontal);
        assert_eq!(result.settings.rotate_degrees, 90);
        assert!(result.settings.deinterlace);
        assert_eq!(result.settings.encoder_threads, 4);
        assert!(result.skipped.is_empty());
    }

    #[test]
    fn imports_watermark_path_position_scale_and_opacity() {
        let xml = r#"<Shutter>
            <Settings>
                <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
                <Component><Type>JCheckBox</Type><Name>caseAddWatermark</Name><Value>true</Value></Component>
                <Component><Name>textWatermarkSize</Name><Value>50</Value></Component>
                <Component><Name>textWatermarkOpacity</Name><Value>75</Value></Component>
            </Settings>
            <Watermark>
                <Component><Name>watermarkFile</Name><Value>/path/to/logo.png</Value></Component>
                <Component><Name>watermarkPreset</Name><Value>watermarkCenter</Value></Component>
            </Watermark>
        </Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.watermark_path, "/path/to/logo.png");
        assert_eq!(result.settings.watermark_position, 4);
        assert_eq!(result.settings.watermark_scale_percent, 50);
        assert_eq!(result.settings.watermark_opacity, 75);
        assert!(result.applied.iter().any(|s| s.contains("Watermark path")));
        assert!(result.applied.iter().any(|s| s.contains("Watermark position: 4")));
        assert!(result.applied.iter().any(|s| s.contains("Watermark scale: 50%")));
        assert!(result.applied.iter().any(|s| s.contains("Watermark opacity: 75%")));
        assert!(result.skipped.is_empty());
    }

    #[test]
    fn reports_unrecognized_watermark_position() {
        let xml = r#"<Shutter>
            <Settings>
                <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
                <Component><Type>JCheckBox</Type><Name>caseAddWatermark</Name><Value>true</Value></Component>
            </Settings>
            <Watermark>
                <Component><Name>watermarkFile</Name><Value>/path/to/logo.png</Value></Component>
                <Component><Name>watermarkPreset</Name><Value>watermarkInvalid</Value></Component>
            </Watermark>
        </Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.watermark_path, "/path/to/logo.png");
        assert_eq!(result.settings.watermark_position, 8);
        assert!(result.skipped.iter().any(|s| s.contains("Unrecognized watermark position")));
    }

    #[test]
    fn skips_watermark_when_checkbox_disabled() {
        let xml = r#"<Shutter>
            <Settings>
                <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
                <Component><Type>JCheckBox</Type><Name>caseAddWatermark</Name><Value>false</Value></Component>
            </Settings>
            <Watermark>
                <Component><Name>watermarkFile</Name><Value>/path/to/logo.png</Value></Component>
                <Component><Name>watermarkPreset</Name><Value>watermarkCenter</Value></Component>
            </Watermark>
        </Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.watermark_path, "");
        assert_eq!(result.settings.watermark_position, 8);
    }

    #[test]
    fn skips_watermark_scale_out_of_range() {
        let xml = r#"<Shutter>
            <Settings>
                <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
                <Component><Type>JCheckBox</Type><Name>caseAddWatermark</Name><Value>true</Value></Component>
                <Component><Name>textWatermarkSize</Name><Value>150</Value></Component>
            </Settings>
            <Watermark>
                <Component><Name>watermarkFile</Name><Value>/path/to/logo.png</Value></Component>
                <Component><Name>watermarkPreset</Name><Value>watermarkTopLeft</Value></Component>
            </Watermark>
        </Shutter>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.watermark_path, "/path/to/logo.png");
        assert_eq!(result.settings.watermark_position, 0);
        assert_eq!(result.settings.watermark_scale_percent, 20);
        assert!(result.skipped.iter().any(|s| s.contains("Unsupported watermark scale")));
    }

    #[test]
    fn imports_watermark_from_flat_settings_section() {
        let xml = r#"<Settings>
            <Component><Name>comboFonctions</Name><Value>H.264</Value></Component>
            <Component><Type>JCheckBox</Type><Name>caseAddWatermark</Name><Value>true</Value></Component>
            <Component><Name>watermarkFile</Name><Value>/path/to/logo.png</Value></Component>
            <Component><Name>watermarkPreset</Name><Value>watermarkBottomRight</Value></Component>
            <Component><Name>textWatermarkSize</Name><Value>30</Value></Component>
            <Component><Name>textWatermarkOpacity</Name><Value>90</Value></Component>
        </Settings>"#;
        let result = import_xml(xml, &Settings::default()).unwrap();
        assert_eq!(result.settings.watermark_path, "/path/to/logo.png");
        assert_eq!(result.settings.watermark_position, 8);
        assert_eq!(result.settings.watermark_scale_percent, 30);
        assert_eq!(result.settings.watermark_opacity, 90);
        assert!(result.skipped.is_empty());
    }

    #[test]
    fn imports_rewrap_family_functions() {
        let rewrap = r#"<Settings><Component><Name>comboFonctions</Name><Value>Rewrap</Value></Component></Settings>"#;
        let imported = import_xml(rewrap, &Settings::default()).unwrap();
        assert_eq!(imported.settings.preset, Preset::Rewrap);
        assert!(imported.applied.iter().any(|s| s.contains("Rewrap")));

        let conform = r#"<Settings><Component><Name>comboFonctions</Name><Value>Conform</Value></Component></Settings>"#;
        let imported = import_xml(conform, &Settings::default()).unwrap();
        assert_eq!(imported.settings.preset, Preset::Conform);
        assert!(imported.applied.iter().any(|s| s.contains("Conform")));

        let mixed = r#"<Settings><Component><Name>comboFonctions</Name><Value>  ReWrap  </Value></Component></Settings>"#;
        let imported = import_xml(mixed, &Settings::default()).unwrap();
        assert_eq!(imported.settings.preset, Preset::Rewrap);
    }

    #[test]
    fn imports_replace_audio_is_recognized_but_needs_replacement_file() {
        let xml = r#"<Settings><Component><Name>comboFonctions</Name><Value>Replace audio</Value></Component></Settings>"#;
        let result = import_xml(xml, &Settings::default());
        // ReplaceAudio is a recognized function (not "unsupported"), but import cannot
        // complete until the user selects a replacement audio file in the app.
        assert!(matches!(result, Err(ref e) if e.contains("needs a replacement audio file")));
    }

    #[test]
    fn imports_video_codec_functions() {
        let cases = [
            ("MPEG-1", Preset::Mpeg1),
            ("MPEG-2", Preset::Mpeg2),
            ("MJPEG", Preset::Mjpeg),
            ("Xvid", Preset::Xvid),
            ("WMV", Preset::Wmv),
            ("Theora", Preset::Theora),
            ("AVC-Intra 100", Preset::AvcIntra),
            ("XDCAM HD422", Preset::XdcamHd422),
            ("XDCAM HD 35", Preset::XdcamHd35),
            ("Blu-ray", Preset::Bluray),
            ("DVD", Preset::Dvd),
            ("FFV1", Preset::Ffv1),
            ("HAP", Preset::Hap),
            ("GoPro CineForm", Preset::CineForm),
            ("CineForm", Preset::CineForm),
            ("XAVC", Preset::Xavc),
            ("XAVC Long GOP", Preset::XavcLongGop),
            ("H.266", Preset::H266),
            ("VP8", Preset::Vp8),
            ("Uncompressed", Preset::Uncompressed),
        ];
        for (function, expected) in cases {
            let xml = format!(r#"<Settings><Component><Name>comboFonctions</Name><Value>{function}</Value></Component></Settings>"#);
            let imported = import_xml(&xml, &Settings::default()).unwrap_or_else(|e| panic!("{function} failed to import: {e}"));
            assert_eq!(imported.settings.preset, expected, "function {function}");
            assert!(imported.applied.iter().any(|s| s.contains(function)), "applied mentions {function}");
        }
    }

    #[test]
    fn imports_audio_codec_functions() {
        let cases = [
            ("AIFF", Preset::Aiff),
            ("AC3", Preset::Ac3),
            ("Dolby Digital Plus", Preset::Eac3),
            ("EAC3", Preset::Eac3),
            ("Dolby TrueHD", Preset::TrueHd),
            ("TrueHD", Preset::TrueHd),
            ("Vorbis", Preset::Vorbis),
        ];
        for (function, expected) in cases {
            let xml = format!(r#"<Settings><Component><Name>comboFonctions</Name><Value>{function}</Value></Component></Settings>"#);
            let imported = import_xml(&xml, &Settings::default()).unwrap_or_else(|e| panic!("{function} failed to import: {e}"));
            assert_eq!(imported.settings.preset, expected, "function {function}");
            assert!(imported.applied.iter().any(|s| s.contains(function)), "applied mentions {function}");
        }
    }

    #[test]
    fn refuses_ambiguous_and_ai_only_functions() {
        for function in ["Web video", "Merge", "Colorize", "Blur faces", "Background remover",
            "Audio separation", "Video inserts", "Subtitling", "Cut detection",
            "Media offline detection", "Extract"] {
            let xml = format!(r#"<Settings><Component><Name>comboFonctions</Name><Value>{function}</Value></Component></Settings>"#);
            assert!(import_xml(&xml, &Settings::default()).is_err(), "function {function} should be rejected");
        }
    }

    #[test]
    fn imports_cut_without_re_encoding_as_cut_preset() {
        let xml = r#"<Settings><Component><Name>comboFonctions</Name><Value>Cut without re-encoding</Value></Component></Settings>"#;
        let result = import_xml(xml, &Settings::default()).expect("Cut preset should import");
        assert_eq!(result.settings.preset, Preset::Cut);
        assert!(result.applied.iter().any(|a| a.contains("Cut without re-encoding")));
    }
}
