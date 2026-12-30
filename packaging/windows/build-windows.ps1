$ErrorActionPreference = "Stop"

$Root = (Resolve-Path "$PSScriptRoot\..\..").Path
$Dist = Join-Path $Root "dist"
$Stage = Join-Path $Dist "SmashVodSplitter-windows-x64"

Set-Location $Root
Write-Host "Building vod-splitter.exe (release, DirectX, no console window)..."
cargo build --release -p vod-app --bin vod-splitter

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root "target" }
$Bin = Join-Path $TargetDir "release\vod-splitter.exe"

if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item $Bin (Join-Path $Stage "vod-splitter.exe")
Copy-Item (Join-Path $PSScriptRoot "START-HERE.txt") (Join-Path $Stage "START-HERE.txt")

if ($env:BUNDLE_FFMPEG_DIR -and (Test-Path (Join-Path $env:BUNDLE_FFMPEG_DIR "ffmpeg.exe"))) {
    $FfDst = Join-Path $Stage "ffmpeg"
    New-Item -ItemType Directory -Force -Path $FfDst | Out-Null
    Copy-Item (Join-Path $env:BUNDLE_FFMPEG_DIR "ffmpeg.exe") $FfDst
    Copy-Item (Join-Path $env:BUNDLE_FFMPEG_DIR "ffprobe.exe") $FfDst
    foreach ($doc in @("LICENSE", "LICENSE.txt", "README.txt")) {
        $src = Join-Path $env:BUNDLE_FFMPEG_DIR $doc
        if (Test-Path $src) {
            Copy-Item $src $FfDst
        }
    }
    Write-Host "Bundled ffmpeg.exe and ffprobe.exe"
} else {
    Write-Host "Note: set BUNDLE_FFMPEG_DIR to bundle ffmpeg.exe + ffprobe.exe."
}

$Zip = Join-Path $Dist "SmashVodSplitter-windows-x64.zip"
if (Test-Path $Zip) { Remove-Item -Force $Zip }
Compress-Archive -Path $Stage -DestinationPath $Zip
Write-Host "Packaged: $Zip"
