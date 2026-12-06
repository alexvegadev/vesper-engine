## Summary

<!-- Describe what this PR changes and why. -->

## Gitflow Branch Check

- [ ] **Feature / Bugfix PR**: `feature/*` or `bugfix/*` -> `develop`
- [ ] **Release PR**: `release/vX.Y.Z` -> `main` (and remember to back-merge `main` -> `develop` after release)
- [ ] **Hotfix PR**: `hotfix/vX.Y.Z` -> `main` (and remember to back-merge `main` -> `develop` after release)

## Verification

- [ ] `cargo test --workspace` passes
- [ ] Updated `CHANGELOG.md` (for user-facing changes)
- [ ] Verified version bump in `Cargo.toml` & `Cargo.lock` (for `release/*` and `hotfix/*` PRs)
