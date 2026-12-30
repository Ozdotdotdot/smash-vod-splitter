<div align="center">
  <img src="packaging/icons/app-icon-512.png" width="96" height="96" alt="Smash VOD Splitter icon" />
  <h1>Smash VOD Splitter</h1>
  <p><strong>Turn full Smash Ultimate tournament VODs into titled set clips in seconds.</strong></p>
  <p>
    <a href="https://github.com/Ozdotdotdot/smash-vod-splitter/releases/latest"><strong>Download Latest Release</strong></a>
    &nbsp;&middot;&nbsp;
    <a href="#how-it-works">How it works</a>
    &nbsp;&middot;&nbsp;
    <a href="#install">Install</a>
    &nbsp;&middot;&nbsp;
    <a href="#build-from-source">Build from source</a>
  </p>
</div>

<br />

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.png" />
    <img src="docs/assets/hero-dark.png" width="100%" alt="Smash VOD Splitter editor showing a tournament recording split into matched sets with live video playback, overview ribbon, zoomed trim bar, and edge frames" />
  </picture>
</p>

<br />

You finish running a 3-hour local or Twitch stream and end up with one massive recording and a dozen sets to chop up, title, and upload to YouTube. Doing it by hand in Premiere or DaVinci means an hour of scrubbing, guessing set names, and waiting on re-encodes.

**Smash VOD Splitter** is a fast, native desktop app (Windows, macOS, and Linux) built in Rust and [GPUI](https://www.gpui.rs/). Drop in a full tournament recording alongside its Start.gg bracket link, review the handful of edges that actually need a human eye, and export ready-to-upload MP4s in seconds — completely locally, without ever touching your original file.

---

## Download

Pre-built binaries are published on the [**Releases**](https://github.com/Ozdotdotdot/smash-vod-splitter/releases/latest) page:

| Platform | Package | Notes |
| --- | --- | --- |
| **Windows (x64)** | `SmashVodSplitter-windows-x64.zip` | **Ready to run.** FFmpeg is bundled inside the zip, statically linked (no VC++ Redistributable needed). |
| **macOS (Apple Silicon)** | `SmashVodSplitter-macos-arm64.zip` | Native Metal app (`.app` bundle). Uses Homebrew / `PATH` `ffmpeg`. |
| **Linux (x64)** | [Build from source](#build-from-source) | Native Vulkan app with `ffmpeg` on `PATH`. |

---

## How it works

### 1. Drop a VOD and its Start.gg link

Drag in any `MP4`, `MKV`, `MOV`, `TS`, or `WebM` recording and paste the event or bracket URL from Start.gg (optional — leaving it blank still splits every game and groups sets from the video alone).

<p align="center">
  <img src="docs/assets/welcome-dark.png" width="760" alt="Welcome screen with a tournament VOD dropped on the left and a Start.gg bracket link previewing sets on the right" />
</p>

### 2. Fast keyframe scan & automatic bracket matching

Instead of decoding every frame, the scanner reads keyframes first to locate the Smash HUD and match timer — scanning a 1-hour 720p/1080p recording in roughly **3–10 seconds** (300–1000× realtime). It reads the stream scoreboard via native OS OCR (Apple Vision on macOS, WinRT OCR on Windows) and matches games against the Start.gg bracket to group and title every set automatically.

Real tournament streams are messy: TOs forget to update the overlay, commentators leave games mid-screen, or replays pop up between matches. Rather than silently guessing wrong, uncertain boundaries are queued under **Needs a look** so you only check the 2–3 spots that matter.

### 3. Trim with immediate visual feedback

Play directly inside the app (`Space`), click any set or game on the color-coded ribbon to jump without pausing, drag a green **Start** or amber **End** handle to preview exactly what gets cut before releasing, or click a Start/End edge thumbnail to nudge the cut cleanly.

<p align="center">
  <img src="docs/assets/trim-detail.png" width="880" alt="Zoomed trim bar showing red diagonal-hatched cut preview, live floating time delta pill, and Start/End edge thumbnails" />
</p>

### 4. Export sets in seconds

| Mode | Speed | How it works |
| --- | --- | --- |
| **Fast** *(default)* | **~500–800× realtime** (seconds for a full tournament) | Lossless stream copy (`-c copy`). Zero quality loss; clip starts snap to the nearest keyframe (typically 0–5 s early). |
| **Exact** | Hardware-accelerated (`NVENC` / `QuickSync` / `AMF` / `VideoToolbox`, fallback `x264`) | Re-encodes for frame-exact cuts down to the exact moment you picked. |

Export full **Sets**, individual **Games**, or **Sets and games**, with every file named cleanly (e.g. `Winners Final - Sparg0 vs Light - Full.mp4`).

---

## Why native?

- **Instant startup & smooth scrubbing** — GPU-rendered native UI (Direct3D 11 + DirectWrite on Windows, Metal on macOS, Vulkan on Linux) with automatic OS Light/Dark mode.
- **100% local & non-destructive** — your VOD never leaves your machine and is never modified. Network access is only used if you paste a Start.gg link.
- **Works with real-world formats** — OBS / Streamlabs recordings, Twitch VOD downloads, YouTube archives (`H.264`, `H.265/HEVC`, `VP9`, `AV1`, `MP4`, `MKV`, `MOV`, `TS`, `WebM`).

---

## Install

### Windows
1. Download `SmashVodSplitter-windows-x64.zip` from [Releases](https://github.com/Ozdotdotdot/smash-vod-splitter/releases/latest).
2. **Extract the entire zip folder** first (keep the `ffmpeg` folder next to `vod-splitter.exe`).
3. Double-click `vod-splitter.exe`.
   - *First launch note:* Because the app is not yet signed with a paid Windows Authenticode certificate, Windows SmartScreen may show a warning — click **More info → Run anyway**.

### macOS
1. Install FFmpeg if you don't already have it: `brew install ffmpeg`
2. Download and unzip `SmashVodSplitter-macos-arm64.zip`, then move **Smash VOD Splitter.app** to `/Applications`.
   - *First launch note:* If macOS blocks the unsigned app, right-click the app → **Open**, or run `xattr -dr com.apple.quarantine "/Applications/Smash VOD Splitter.app"`.

---

<details>
<summary><strong>Keyboard shortcuts</strong> (also available anytime via <code>?</code> or <code>Cmd/Ctrl+K</code>)</summary>

| Key | Action |
| --- | --- |
| `Space` | Play / Pause |
| `←` / `→` | Skip 5 s (`Shift` for 15 s) |
| `,` / `.` | Step 1 frame |
| `M` | Mute |
| `I` / `O` | Set start / end cut to playhead |
| `[` / `]` | Nudge start cut ±0.5 s (`Shift` for ±5 s) |
| `Q` / `W` | Preview start / end cut |
| `Enter` | Approve flagged item and jump to next |
| `N` | Next item that needs a look |
| `Cmd/Ctrl+Z` / `Cmd/Ctrl+Shift+Z` (`Ctrl+Y`) | Undo / Redo |
| `Cmd/Ctrl+O` | Open video |
| `?` or `Cmd/Ctrl+K` | Show keyboard shortcuts |
| `Esc` | Close popover / export sheet, or cancel drag / scan |

</details>

<details>
<summary id="build-from-source"><strong>Build from source &amp; packaging</strong></summary>

Requires [Rust](https://rustup.rs/) (stable) and `ffmpeg` + `ffprobe` on `PATH` (or inside an `ffmpeg/` folder next to the binary).

```bash
# Run the desktop app
cargo run --release -p vod-app --bin vod-splitter

# Run the headless CLI scanner
cargo run --release -p vod-core --bin vod-cli -- scan path/to/vod.mp4

# Run all tests
cargo test --workspace
```

**Linux build dependencies (Ubuntu / Debian):**
```bash
sudo apt-get install -y libasound2-dev libfontconfig1-dev libvulkan-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libwayland-dev
```

**Packaging scripts:**
- Windows `.zip`: `packaging/windows/build-windows.ps1` (set `BUNDLE_FFMPEG_DIR` to bundle `ffmpeg.exe` + `ffprobe.exe`)
- macOS `.app` & `.zip`: `./packaging/macos/build-app.sh`

</details>

---

## License

MIT
