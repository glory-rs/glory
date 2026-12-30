# Coordinated release versions

Glory 0.14.2 uses Apace 0.6.1, Takia 0.17.1 and Wingy 0.32.1.
Publish Glory before Sapid, after validating the exact published engine prerequisites.
For local development keep Glory, Apace, Stylot, Takia and Wingy side by side.
The local Apace and Glory workspaces share Stylot 0.26.0 through path dependencies.
See [engine setup](engine-forks.md) for the source checks and publication status.

The core and CLI require Rust 1.99. Local Apace builds require Rust 1.100.
The workspaces use resolver 3. Cargo.lock files
in library, example and benchmark workspaces are ignored; the separate website
repository retains its lockfiles. Check scripts generate a missing local lock once
and then use --locked. To explicitly refresh an existing resolution, run cargo update.

Dependencies were checked against crates.io on 2026-12-10 and updated to the
latest versions compatible with Rust 1.99 and their shared public types.
The published Apace 0.6.1 shares Stylo 0.23.0, AnyRender 0.14.0 and the corresponding
renderer and scene serialization versions with Glory. Fontique 0.12.0
also stays aligned with Apace's text stack. Historical benchmark comparison
dependencies remain on the versions they measure.

Normal development CI checks pinned sibling commits. Frozen publication checks
use exact release tags and published engine sources. Registry-only consumers
independently verify the packaged dependency graph; sibling-source checks alone
do not establish registry compatibility.
See [licensing](licensing.md) for Apache-2.0 and retained third-party notices.
