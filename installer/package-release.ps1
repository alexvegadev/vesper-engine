<#
.SYNOPSIS
    Build optimized release binaries, portable ZIP, NSIS (.exe) and WiX v4 (.msi) installers, and SHA256SUMS.txt.
.PARAMETER Version
    SemVer version string (e.g. 0.1.0 or 0.2.0-rc.1). Defaults to [workspace.package].version from Cargo.toml.
.PARAMETER SkipBuild
    Skip running `cargo build --workspace --release` and package existing binaries in target\release.
.PARAMETER RequireInstallers
    Fail if makensis (NSIS) or wix (WiX v4) is not available on PATH. Recommended for CI release builds.
#>
param(
    [string]$Version,
    [switch]$SkipBuild,
    [switch]$RequireInstallers
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistDir = Join-Path $RepoRoot "dist"
$ReleaseDir = Join-Path $RepoRoot "target\release"

if (-not $Version) {
    $cargoToml = Get-Content -Path (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?ms)\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine workspace version from Cargo.toml. Pass -Version explicitly."
    }
}

$Version = $Version.TrimStart('v')
if ($Version -notmatch '^(\d+\.\d+\.\d+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$') {
    throw "Invalid SemVer version '$Version'. Expected format: X.Y.Z or X.Y.Z-prerelease"
}
# Windows Installer MSI Package/@Version requires strictly numeric major.minor.patch
$MsiVersion = $Matches[1]

Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "==> Building Vesper Engine v$Version release binaries..." -ForegroundColor Cyan
        cargo build --workspace --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }
    }

    # Start from a clean dist/ directory so stale artifacts are never hashed or published
    if (Test-Path $DistDir) {
        Remove-Item -Recurse -Force $DistDir
    }
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null

    # 1. Stage portable ZIP archive
    $StageDir = Join-Path $DistDir "vesper-engine-$Version-windows-x64"
    New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

    foreach ($bin in @("vesper-daemon.exe", "vesper-cli.exe", "vesper-ui.exe")) {
        $src = Join-Path $ReleaseDir $bin
        if (-not (Test-Path $src)) { throw "Missing release binary: $src" }
        Copy-Item $src -Destination $StageDir
    }
    foreach ($doc in @("README.md", "LICENSE", "CHANGELOG.md")) {
        $docPath = Join-Path $RepoRoot $doc
        if (Test-Path $docPath) {
            Copy-Item $docPath -Destination $StageDir
        }
    }
    if (Test-Path (Join-Path $RepoRoot "examples")) {
        Copy-Item -Recurse (Join-Path $RepoRoot "examples") -Destination (Join-Path $StageDir "examples")
    }

    $ZipPath = Join-Path $DistDir "vesper-engine-$Version-windows-x64.zip"
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    Remove-Item -Recurse -Force $StageDir
    Write-Host "==> Created portable archive: $ZipPath" -ForegroundColor Green

    # 2. Build NSIS installer if makensis is installed
    $makensis = Get-Command makensis -ErrorAction SilentlyContinue
    if ($makensis) {
        Write-Host "==> Building NSIS installer..." -ForegroundColor Cyan
        & $makensis.Source "/DVERSION=$Version" (Join-Path $RepoRoot "installer\vesper-engine.nsi")
        if ($LASTEXITCODE -ne 0) { throw "makensis failed" }
        $NsisPath = Join-Path $DistDir "vesper-engine-$Version-setup.exe"
        if (-not (Test-Path $NsisPath)) { throw "Expected NSIS installer not produced: $NsisPath" }
        Write-Host "==> Created NSIS installer: $NsisPath" -ForegroundColor Green
    } elseif ($RequireInstallers) {
        throw "makensis not found on PATH (required by -RequireInstallers)"
    } else {
        Write-Host "==> Skipping NSIS installer (makensis not found on PATH)" -ForegroundColor Yellow
    }

    # 3. Build WiX v4 MSI installer if wix is installed
    $wix = Get-Command wix -ErrorAction SilentlyContinue
    if ($wix) {
        Write-Host "==> Building WiX v4 MSI installer (MSI version $MsiVersion)..." -ForegroundColor Cyan
        $MsiPath = Join-Path $DistDir "vesper-engine-$Version-x64.msi"
        & $wix.Source build (Join-Path $RepoRoot "installer\vesper-engine.wxs") `
            -ext WixToolset.UI.wixext -loc (Join-Path $RepoRoot "installer\en-us.wxl") `
            -d "Version=$MsiVersion" -o $MsiPath
        if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
        if (-not (Test-Path $MsiPath)) { throw "Expected MSI installer not produced: $MsiPath" }
        Write-Host "==> Created MSI installer: $MsiPath" -ForegroundColor Green
    } elseif ($RequireInstallers) {
        throw "wix CLI not found on PATH (required by -RequireInstallers)"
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
