<#
.SYNOPSIS
    Build optimized release binaries, portable ZIP, optional MSI/NSIS installers, and SHA256SUMS.txt.
#>
param(
    [string]$Version = "0.1.0",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$DistDir = Join-Path $RepoRoot "dist"
$ReleaseDir = Join-Path $RepoRoot "target\release"

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "==> Building Vesper Engine release binaries..." -ForegroundColor Cyan
        cargo build --workspace --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

    # 1. Stage portable ZIP archive
    $StageDir = Join-Path $DistDir "vesper-engine-$Version-windows-x64"
    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    foreach ($bin in @("vesper-daemon.exe", "vesper-cli.exe", "vesper-ui.exe")) {
        $src = Join-Path $ReleaseDir $bin
        if (-not (Test-Path $src)) { throw "Missing release binary: $src" }
        Copy-Item $src -Destination $StageDir
    }
    if (Test-Path (Join-Path $RepoRoot "examples")) {
        Copy-Item -Recurse (Join-Path $RepoRoot "examples") -Destination (Join-Path $StageDir "examples")
    }

    $ZipPath = Join-Path $DistDir "vesper-engine-$Version-windows-x64.zip"
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    Remove-Item -Recurse -Force $StageDir
    Write-Host "==> Created portable archive: $ZipPath" -ForegroundColor Green

    # 2. Build NSIS installer if makensis is installed
    $makensis = Get-Command makensis -ErrorAction SilentlyContinue
    if ($makensis) {
        Write-Host "==> Building NSIS installer..." -ForegroundColor Cyan
        & $makensis.Source "/DVERSION=$Version" (Join-Path $RepoRoot "installer\vesper-engine.nsi")
        if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
    } else {
        Write-Host "==> Skipping NSIS installer (makensis not found on PATH)" -ForegroundColor Yellow
    }

    # 3. Build WiX v4 MSI installer if wix is installed
    $wix = Get-Command wix -ErrorAction SilentlyContinue
    if ($wix) {
        Write-Host "==> Building WiX v4 MSI installer..." -ForegroundColor Cyan
        $MsiPath = Join-Path $DistDir "vesper-engine-$Version-x64.msi"
        & $wix.Source build (Join-Path $RepoRoot "installer\vesper-engine.wxs") -d "Version=$Version" -o $MsiPath
        if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
    } else {
        Write-Host "==> Skipping MSI installer (wix CLI not found on PATH)" -ForegroundColor Yellow
    }

    # 4. Generate SHA256SUMS.txt for GitHub Releases self-updater verification
    $SumsPath = Join-Path $DistDir "SHA256SUMS.txt"
    $lines = @("# Vesper Engine v$Version release checksums")
    Get-ChildItem -Path $DistDir -File | Where-Object { $_.Name -ne "SHA256SUMS.txt" } | Sort-Object Name | ForEach-Object {
        $hash = (Get-FileHash -Algorithm SHA256 -Path $_.FullName).Hash.ToLowerInvariant()
        $lines += "$hash  $($_.Name)"
    }
    $lines | Set-Content -Path $SumsPath -Encoding ASCII
    Write-Host "==> Wrote checksums: $SumsPath" -ForegroundColor Green
    Get-Content $SumsPath
}
finally {
    Pop-Location
}
