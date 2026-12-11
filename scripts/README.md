# Glory Scripts

Scripts under `scripts/` are organized into layers by role:

- **`scripts/` (root entrypoints):** Primary developer and CI entrypoints:
  - Validation gates: `check-semantic-ui.ps1`, `check-semantic-apple.sh`, `check-semantic-linux.sh`, `check-engine-forks.py`, `check-dependencies.py`, `check-current-docs.py`
  - Release & registry verification: `release.py`, `verify-registry.py`
- **`scripts/ci/`:** Internal CI, engine checkout, lockfile preparation, build-path, documentation-policy, and package-registry helpers.
- **`scripts/tests/`:** Python unit tests for tooling and standalone downstream compiler diagnostic checks.
- **`scripts/web/`:** WASM fixture builders, browser acceptance, and SSR HTTP stream verification.
- **`scripts/native/`:** Native renderer boundaries, AccessKit UIA, and profiling.
- **`scripts/apple/`:** Apple/macOS signing, provisioning, manifest, environment, and clipboard guard helpers.

Use lowercase kebab-case for directory and command names. Internal CI Python
modules use snake_case, and discoverable Python tests use `test_*.py`.
