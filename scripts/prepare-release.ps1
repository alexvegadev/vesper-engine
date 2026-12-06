<#
.SYNOPSIS
    Prepare a Gitflow release or hotfix by bumping workspace version, syncing Cargo.lock, and updating CHANGELOG.md.
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\prepare-release.ps1 -Version 0.2.0 -StartBranch
.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\prepare-release.ps1 -Version 0.1.1 -Hotfix -StartBranch
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,

    [switch]$StartBranch,
    [switch]$Hotfix,
    [switch]$SkipLockUpdate
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$Version = $Version.Trim().TrimStart('v')

if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$') {
    throw "Invalid SemVer version '$Version'. Expected format: X.Y.Z or X.Y.Z-prerelease"
}

$Tag = "v$Version"
$BranchType = if ($Hotfix) { "hotfix" } else { "release" }
$BaseBranch = if ($Hotfix) { "main" } else { "develop" }
$TargetBranch = "$BranchType/$Tag"

function Write-Utf8NoBom {
    param([string]$Path, [string]$Content)
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

Push-Location $RepoRoot
try {
    if ($StartBranch) {
        $status = git status --porcelain
        if ($status) {
            throw "Working tree is not clean. Commit or stash changes before using -StartBranch."
        }
        Write-Host "==> Creating $TargetBranch from $BaseBranch..." -ForegroundColor Cyan
        git checkout $BaseBranch
        if ($LASTEXITCODE -ne 0) { throw "Failed to checkout $BaseBranch" }
        git checkout -b $TargetBranch
        if ($LASTEXITCODE -ne 0) { throw "Failed to create branch $TargetBranch" }
    }

    # 1. Bump [workspace.package].version in root Cargo.toml
    $cargoPath = Join-Path $RepoRoot "Cargo.toml"
    $cargoContent = Get-Content -Path $cargoPath -Raw
    $updatedCargo = [regex]::Replace(
        $cargoContent,
        '(?ms)(\[workspace\.package\].*?^\s*version\s*=\s*")([^"]+)(")',
        { param($m) $m.Groups[1].Value + $Version + $m.Groups[3].Value },
        1
    )
    if ($updatedCargo -eq $cargoContent) {
        Write-Host "==> Cargo.toml already at version $Version" -ForegroundColor Yellow
    } else {
        Write-Utf8NoBom -Path $cargoPath -Content $updatedCargo
        Write-Host "==> Updated Cargo.toml workspace version to $Version" -ForegroundColor Green
    }

    # 2. Refresh Cargo.lock workspace package versions
    if (-not $SkipLockUpdate) {
        $cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
        if ($cargoCmd) {
            Write-Host "==> Updating Cargo.lock..." -ForegroundColor Cyan
            $prevErrorAction = $ErrorActionPreference
            $ErrorActionPreference = "Continue"
            try {
                & $cargoCmd.Source update --workspace --offline
                if ($LASTEXITCODE -ne 0) {
                    & $cargoCmd.Source metadata --format-version 1 | Out-Null
                }
            }
            finally {
                $ErrorActionPreference = $prevErrorAction
            }
        }
    }

    # 3. Stamp CHANGELOG.md if an [Unreleased] heading is present
    $changelogPath = Join-Path $RepoRoot "CHANGELOG.md"
    if (Test-Path $changelogPath) {
        $today = Get-Date -Format "yyyy-MM-dd"
        $escapedVersion = [regex]::Escape($Version)
        $changelog = Get-Content -Path $changelogPath -Raw
        if ($changelog -match "## \[$escapedVersion\] - Unreleased") {
            $changelog = $changelog -replace "## \[$escapedVersion\] - Unreleased", "## [$Version] - $today"
            Write-Utf8NoBom -Path $changelogPath -Content $changelog
            Write-Host "==> Stamped existing [$Version] section in CHANGELOG.md ($today)" -ForegroundColor Green
        } elseif ($changelog -notmatch "## \[$escapedVersion\]") {
            $changelog = $changelog -replace "## \[Unreleased\]", "## [Unreleased]`r`n`r`n## [$Version] - $today"
            $repoUrl = "https://github.com/alexvegadev/vesper-engine"
            if ($changelog -match '\[Unreleased\]: .+/compare/([^.\r\n]+)\.\.\.HEAD') {
                $prevTag = $Matches[1]
                $changelog = $changelog -replace '\[Unreleased\]: [^\r\n]+', "[Unreleased]: $repoUrl/compare/$Tag...HEAD`r`n[$Version]: $repoUrl/compare/$prevTag...$Tag"
            }
            Write-Utf8NoBom -Path $changelogPath -Content $changelog
            Write-Host "==> Added [$Version] - $today section to CHANGELOG.md" -ForegroundColor Green
        } else {
            Write-Host "==> CHANGELOG.md already has a [$Version] entry" -ForegroundColor Yellow
        }
    }

    Write-Host ""
    Write-Host "Release preparation complete for $Tag!" -ForegroundColor Green
    Write-Host "Next Gitflow steps:" -ForegroundColor Cyan
    Write-Host "  1. Review changes: git diff"
    Write-Host "  2. Run tests:      cargo test --workspace"
    Write-Host "  3. Commit bump:    git add Cargo.toml Cargo.lock CHANGELOG.md; git commit -m `"chore(release): prepare $Tag`""
    Write-Host "  4. Push branch:    git push -u origin $TargetBranch"
    Write-Host "  5. Open PR $TargetBranch -> main, merge when CI is green"
    Write-Host "  6. Tag & publish:  git checkout main; git pull; git tag -a $Tag -m `"Release $Tag`"; git push origin $Tag"
    Write-Host "  7. Sync develop:   git checkout develop; git pull; git merge main; git push origin develop"
}
finally {
    Pop-Location
}
