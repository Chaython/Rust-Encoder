# Rust Encoder 1.0.0 — Stable

Rust-native desktop media transcoder and batch converter, built as a
parity clone of the Shutter Encoder 20.6 core workflow.

## What's inside

- **Queue-based batch conversion** with per-job settings, drag-and-drop
  file intake, and durable queue persistence.
- **Live preview with a Shutter-style seek timeline**: volume histogram
  bars drawn inside the track, drag-to-scrub with live frame updates,
  range marking (Mark In / Mark Out), and ±5 s jumps.
- **Frame-accurate stepping** — tap or hold the arrow keys to step one
  frame or accelerate through the file; a bounded frame cache plus
  prefetch keeps repeated steps instant.
- **Trim range preview** that holds the final frame at end-of-file,
  plus A/V sync checks for marked ranges.
- **Multi-format output** via FFmpeg (video codecs, containers, audio
  extraction), destination folder selection, and background workers that
  never block the UI.
- **Resizable borderless window** — drag any edge or corner to resize;
  the whole title band drags the window.
- **Dark and light themes** matching Shutter Encoder's palette.

## Requirements

- Windows 10/11, x86_64.
- **FFmpeg.** Rust Encoder does not bundle FFmpeg. Either:
  1. install [Shutter Encoder](https://www.shutterencoder.com/) (it
     bundles FFmpeg) and point Settings at its `ffmpeg.exe` /
     `ffprobe.exe`, or
  2. install FFmpeg yourself and make sure it is on your `PATH`.
  The app probes for FFmpeg at startup and tells you what is missing.

## Install

1. Download `rust-encoder-1.0.0-windows-x86_64.zip` below and unzip it.
2. Run `rust-encoder.exe`.

The binary is **not code-signed**. Windows SmartScreen may show a blue
prompt — choose **More info → Run anyway**.

## Verify the download

Each zip has a matching `.sha256` file:

```
certutil -hashfile rust-encoder-1.0.0-windows-x86_64.zip SHA256
```

## License

GPL-3.0-or-later. Source: https://github.com/Chaython/Rust-Encoder
(release built from branch `parity-december-20261220`).
