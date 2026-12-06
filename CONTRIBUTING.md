# Contributing to Vesper Engine

Vesper Engine uses **Gitflow** for branch management and **GitHub Actions** for automated Windows x64 builds and GitHub Releases.

---

## Gitflow Branching Model

| Branch | Purpose | Branches From | Merges Into |
| :--- | :--- | :--- | :--- |
| `main` | Production-ready releases; every release commit is tagged `vX.Y.Z` | — | — |
| `develop` | Integration branch for the next release | `main` | `release/vX.Y.Z` |
| `feature/<name>` | New features and enhancements | `develop` | `develop` |
| `bugfix/<name>` | Non-urgent bug fixes for the upcoming release | `develop` | `develop` |
| `release/vX.Y.Z` | Release stabilization, version bump, and changelog updates | `develop` | `main` and `develop` |
| `hotfix/vX.Y.Z` | Urgent fixes for production releases | `main` | `main` and `develop` |

### Local Gitflow Setup

If you clone a fresh copy and want to use `git-flow` CLI commands (`git flow feature start ...`), initialize local Gitflow config to match this repo:

```powershell
git config --local gitflow.branch.master main
git config --local gitflow.branch.develop develop
git config --local gitflow.prefix.feature feature/
git config --local gitflow.prefix.bugfix bugfix/
git config --local gitflow.prefix.release release/
git config --local gitflow.prefix.hotfix hotfix/
git config --local gitflow.prefix.support support/
git config --local gitflow.prefix.versiontag v
```

Standard `git` commands work identically and require no extra tooling.

---

## Everyday Development Workflow

### 1. Starting a Feature or Bugfix

```powershell
git checkout develop
git pull origin develop
git checkout -b feature/my-feature
# or: git checkout -b bugfix/fix-monitor-dpi
```

Use [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `perf:`, `docs:`, `ci:`, `refactor:`, `chore:`).

### 2. Opening a Pull Request

Push your branch and open a PR targeting **`develop`**:

```powershell
git push -u origin feature/my-feature
```

GitHub Actions (`CI`) automatically enforces the Gitflow branch policy and runs `cargo test --workspace` on `windows-latest`.

---

## Creating a Release (Gitflow -> GitHub Releases)

Every GitHub Release is built and published automatically by [`.github/workflows/release.yml`](.github/workflows/release.yml) when a SemVer tag (`vX.Y.Z` or `vX.Y.Z-rc.1`) is pushed.

### Step 1 — Start a Release Branch and Bump Version

Run the helper script from a clean repo:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\prepare-release.ps1 -Version 0.1.0 -StartBranch
```

This creates `release/v0.1.0` from `develop`, updates `[workspace.package].version` in `Cargo.toml`, refreshes `Cargo.lock`, and stamps `CHANGELOG.md`.

### Step 2 — Verify, Commit, and Merge into `main`

```powershell
cargo test --workspace
git add Cargo.toml Cargo.lock CHANGELOG.md
git commit -m "chore(release): prepare v0.1.0"
git push -u origin release/v0.1.0
```

Open a PR from `release/v0.1.0` -> **`main`** and wait for `CI` (tests + release build) to pass, then merge.

### Step 3 — Tag `main` to Trigger the GitHub Release

```powershell
git checkout main
git pull origin main
git tag -a v0.1.0 -m "Release v0.1.0"
git push origin v0.1.0
```

Pushing `v0.1.0` triggers the `Release` workflow on `windows-latest`, which:
1. Verifies the tag matches `Cargo.toml`'s workspace version.
2. Runs `cargo test --workspace --locked`.
3. Builds release binaries (`vesper-daemon.exe`, `vesper-ui.exe`, `vesper-cli.exe`).
4. Packages and checksums:
   - `vesper-engine-0.1.0-x64.msi` (WiX v4 MSI installer — preferred by the self-updater)
   - `vesper-engine-0.1.0-setup.exe` (NSIS installer)
   - `vesper-engine-0.1.0-windows-x64.zip` (portable ZIP archive)
   - `SHA256SUMS.txt` (verified by `vesper-catalog::UpdateClient`)
5. Publishes the GitHub Release with auto-generated release notes (tags containing `-`, such as `v0.2.0-rc.1`, are automatically marked as pre-releases).

> **Tip:** You can dry-run the entire Windows packaging pipeline before tagging by triggering the **Release** workflow manually (`Actions -> Release -> Run workflow`) with `publish_release = false`.

### Step 4 — Back-Merge `main` into `develop`

Keep `develop` in sync with the release commit:

```powershell
git checkout develop
git pull origin develop
git merge main
git push origin develop
```

### Hotfixes

For urgent fixes against production (`main`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\prepare-release.ps1 -Version 0.1.1 -Hotfix -StartBranch
# apply fix, commit, PR hotfix/v0.1.1 -> main, tag v0.1.1, then merge main -> develop
```

---

## Recommended GitHub Repository Settings

Configure these once in **Settings -> Branches / Rulesets** on GitHub:

1. **Protect `main`:**
   - Require a pull request before merging
   - Require status checks to pass: `Gitflow Branch Policy`, `Build & Test (Windows x64)`
   - Restrict force pushes and deletions
2. **Protect `develop`:**
   - Require a pull request before merging
   - Require status checks to pass: `Gitflow Branch Policy`, `Build & Test (Windows x64)`
   - Restrict force pushes and deletions
3. **Protect release tags (`v*`):**
   - Add a Tag Ruleset blocking deletion and force updates on `v*`
4. **GitHub Actions permissions (`Settings -> Actions -> General`):**
   - Ensure workflow permissions allow `GITHUB_TOKEN` (the release workflow declares `permissions: contents: write`)
