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

Every GitHub Release is built and published automatically by [`.github/workflows/release.yml`](.github/workflows/release.yml) when **`CI` passes on `main`** for an untagged `[workspace.package].version` in `Cargo.toml` (or manually whenever a matching SemVer tag `vX.Y.Z` / `vX.Y.Z-rc.1` is pushed).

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

### Step 3 — Automatic Release & Tagging (after `CI` passes on `main`)

Merging `release/v0.1.0` into `main` runs `CI` on `main`. Once `CI` succeeds, the `Release` workflow starts automatically via `workflow_run` and:
1. Reads `[workspace.package].version` from `Cargo.toml` and skips if tag `vX.Y.Z` already exists on `origin`.
2. Runs `cargo test --workspace --locked` on `windows-latest`.
3. Builds release binaries (`vesper-daemon.exe`, `vesper-ui.exe`, `vesper-cli.exe`).
4. Packages and checksums:
   - `vesper-engine-0.1.0-x64.msi` (WiX v4 MSI installer — preferred by the self-updater)
   - `vesper-engine-0.1.0-setup.exe` (NSIS installer)
   - `vesper-engine-0.1.0-windows-x64.zip` (portable ZIP archive)
   - `SHA256SUMS.txt` (verified by `vesper-catalog::UpdateClient`)
5. Creates tag `v0.1.0` on the tested `main` commit and publishes the GitHub Release with auto-generated release notes (tags containing `-`, such as `v0.2.0-rc.1`, are automatically marked as pre-releases).

> **Manual tagging / dry-run:** Pushing a matching tag (`git tag -a v0.1.0 -m "Release v0.1.0" && git push origin v0.1.0`) still triggers `Release` directly, and you can dry-run packaging anytime via **Actions -> Release -> Run workflow** with `publish_release = false`.

### Step 4 — Review & Merge the Automated Back-Merge PR (`main` -> `develop`)

When a `release/*` or `hotfix/*` PR is merged into `main`, [`.github/workflows/backmerge.yml`](.github/workflows/backmerge.yml) automatically opens (or updates) a `main` -> `develop` Pull Request referencing the merged PR and commit SHA for full traceability. Review and merge that PR to keep `develop` in sync.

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
   - Ensure workflow permissions allow `GITHUB_TOKEN` (workflows declare explicit `permissions`)
   - Enable **"Allow GitHub Actions to create and approve pull requests"** so `backmerge.yml` can open `main` -> `develop` PRs
   - *(Optional)* If `develop` requires `CI` status checks on the automated back-merge PR, add a Fine-Grained PAT (`Contents: Read`, `Pull requests: Read & Write`) as repo secret `BACKPORT_TOKEN` so PRs opened by `backmerge.yml` trigger `CI`
