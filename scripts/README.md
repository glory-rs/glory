# Glory Scripts

Scripts under `scripts/` are organized into layers by role:

- **`scripts/` (root entrypoints):** Primary developer and CI entrypoints:
  - Validation gates: `check-semantic-ui.ps1`, `check-semantic-apple.sh`, `check-semantic-linux.sh`, `check-engine-forks.py`, `check-dependencies.py`, `check-current-docs.py`
  - Release & registry verification: `release.py`, `verify-registry.py`
- **`scripts/ci/`:** Internal CI, engine checkout, lockfile preparation, build-path, documentation-policy, and package-registry helpers.
- **`scripts/tests/`:** Python unit and regression tests for scripts and release tooling (`test_*.py`).
- **`scripts/web/`:** WASM/display/semantic-web fixture builders and browser acceptance scripts (`build-*.ps1`, `test-semantic-browser.cjs`).
- **`scripts/native/`:** Native renderer boundary, diagnostics, stream acceptance, AccessKit UIA, and profiling scripts.
- **`scripts/apple/`:** Apple/macOS signing, provisioning, manifest, environment, and clipboard guard helpers.
