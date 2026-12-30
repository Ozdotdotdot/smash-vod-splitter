#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIST="$ROOT/dist"
APP="$DIST/Smash VOD Splitter.app"
ARCH="$(uname -m)"

cd "$ROOT"
echo "Building vod-splitter (release, Metal)..."
cargo build --release -p vod-app --bin vod-splitter

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
BIN="$TARGET_DIR/release/vod-splitter"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/ffmpeg"
cp "$BIN" "$APP/Contents/MacOS/vod-splitter"
chmod +x "$APP/Contents/MacOS/vod-splitter"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/packaging/icons/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

# Optional: bundle static ffmpeg & ffprobe if BUNDLE_FFMPEG_DIR is provided
if [[ -n "${BUNDLE_FFMPEG_DIR:-}" && -x "$BUNDLE_FFMPEG_DIR/ffmpeg" && -x "$BUNDLE_FFMPEG_DIR/ffprobe" ]]; then
    cp "$BUNDLE_FFMPEG_DIR/ffmpeg" "$APP/Contents/Resources/ffmpeg/ffmpeg"
    cp "$BUNDLE_FFMPEG_DIR/ffprobe" "$APP/Contents/Resources/ffmpeg/ffprobe"
    chmod +x "$APP/Contents/Resources/ffmpeg/ffmpeg" "$APP/Contents/Resources/ffmpeg/ffprobe"
    echo "Bundled ffmpeg from $BUNDLE_FFMPEG_DIR"
else
    rmdir "$APP/Contents/Resources/ffmpeg" 2>/dev/null || true
    echo "Note: ffmpeg not bundled (app will use Homebrew / PATH ffmpeg; set BUNDLE_FFMPEG_DIR to bundle static binaries)."
fi

codesign --force --deep --sign - "$APP"
echo "Built: $APP"

ZIP="$DIST/SmashVodSplitter-macos-${ARCH}.zip"
rm -f "$ZIP"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"
echo "Packaged: $ZIP"
