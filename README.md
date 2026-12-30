# Smash VOD Splitter

Native Rust + GPUI desktop app for splitting long local Smash Ultimate tournament VODs into individual sets and games for YouTube.

- **100% local & non-destructive** — your original VOD is never modified; Start.gg is queried only when you paste a bracket link
- **Native GPU UI across macOS, Windows, and Linux** — Metal on macOS, Direct3D 11 + DirectWrite (Segoe UI, Per-Monitor DPI v2) on Windows, Vulkan on Linux, with live OS Light/Dark mode tracking
- **Fast keyframe-first HUD & timer scanner** — scans multi-hour 720p/1080p VODs at 300–650× speed, groups games into sets, and matches Start.gg brackets using native OS OCR (Apple Vision on macOS, WinRT `Windows.Media.Ocr` on Windows)
- **Built-in video & audio preview** — smooth scrubbing, play-through seeking, always-on zoomed trim strip with hatched cut preview & eased re-framing, and Start/End edge frames
- **Fast & Exact export** — stream copy in seconds (Fast) or hardware-accelerated re-encode (`VideoToolbox` / `NVENC` / `QuickSync` / `AMF` / `x264`) for frame-exact cuts

## Download

Pre-built Windows (`SmashVodSplitter-windows-x64.zip`, with FFmpeg bundled) and macOS (`SmashVodSplitter-macos-arm64.zip`) packages are published on the [Releases](https://github.com/Ozdotdotdot/smash-vod-splitter/releases) page.

## Build & Run

Requires Rust and `ffmpeg` + `ffprobe` on `PATH` (or in an `ffmpeg/` folder next to the binary).

```bash
cargo run --release -p vod-app --bin vod-splitter
```

CLI benchmark:

```bash
cargo run --release -p vod-core --bin vod-cli -- scan path/to/vod.mp4
```

## Packaging

- **Windows `.zip`** (on Windows): `packaging/windows/build-windows.ps1` (set `BUNDLE_FFMPEG_DIR` to include `ffmpeg.exe` + `ffprobe.exe`)
- **macOS `.app` & `.zip`**: `packaging/macos/build-app.sh`

## Keyboard Shortcuts

Press `?` or `Cmd/Ctrl+K` anywhere in the app to view the full shortcuts reference:

- `Space`: Play / Pause
- `←` / `→`: Skip 5 s (`Shift` for 15 s)
- `,` / `.`: Step 1 frame
- `M`: Mute
- `I` / `O`: Set start / end cut to playhead
- `[` / `]`: Nudge start cut ±0.5 s (`Shift` for ±5 s)
- `Q` / `W`: Preview start / end cut
- `Enter`: Approve flagged item and jump to next
- `N`: Next item that needs a look
- `Cmd/Ctrl+Z` / `Cmd/Ctrl+Shift+Z` (or `Ctrl+Y`): Undo / Redo
- `Cmd/Ctrl+O`: Open video
- `?` or `Cmd/Ctrl+K`: Keyboard shortcuts
- `Esc`: Close popover / export sheet or cancel drag / scan
