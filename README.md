# Smash VOD Splitter

Native Rust + GPUI desktop app for splitting long local Smash Ultimate tournament VODs into individual games and sets for YouTube.

- 100% local & non-destructive (original VOD is never modified; optional Start.gg URL lookup only when provided)
- Native GPU window via GPUI (Metal on macOS, DirectX on Windows, Vulkan on Linux). Light and Dark follow the system; the sun / moon button overrides it
- Keyframe-first HUD & match-timer scanner with automatic set grouping, Start.gg bracket matching (plus Apple Vision OCR on macOS), and split recommendations
- Built-in FFmpeg BGRA + `cpal` video/audio playback for MP4, MKV, MOV, TS, WebM
- Fast (stream copy) and Exact (VideoToolbox / NVENC / QSV / AMF / x264) export

## Build & Run

Requires Rust and `ffmpeg` + `ffprobe` on `PATH` (or in `ffmpeg/` next to the binary).

```bash
cargo run --release -p vod-app --bin vod-splitter
```

CLI benchmark:

```bash
cargo run --release -p vod-core --bin vod-cli -- scan path/to/vod.mp4
```

## Packaging

- macOS `.app`: `packaging/macos/build-app.sh`
- Windows `.zip`: `packaging/windows/build-windows.ps1`

## Shortcuts

- `Space`: Play / Pause
- `,` / `.`: -1 / +1 frame
- `Left` / `Right`: -5 s / +5 s (`Shift` for ±15 s)
- `I` / `O`: Set start / end cut to playhead
- `[` / `]`: Nudge start cut ±0.5 s (`Shift` for ±5 s)
- `Q` / `W`: Preview start / end cut
- `Enter`: Mark as right and go to the next item that needs a look
- `N`: Next item that needs a look
- `M`: Mute
- `T`: Open / close the trim drawer
- `Esc`: Close a popover or the export sheet, or cancel a scan
- `Cmd/Ctrl+Z` / `Cmd/Ctrl+Shift+Z`: Undo / Redo
- `Cmd/Ctrl+O`: Open video
