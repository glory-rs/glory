# Coordinated release versions

Glory 0.15.0 uses Apace 0.7.0, Stylot 0.26.0, Takia 0.17.2 and Wingy 0.32.1.
The Salvo adapter uses Salvo 2.0.0-rc.5. See [engine setup](engine-forks.md)
for the source and checksum checks. Publish Glory before Sapid.

The core and CLI require Rust 1.99. Apace and Salvo builds require Rust 1.100.
The workspaces use resolver 3. Cargo.lock files in library, example and benchmark
workspaces are ignored. The separate website repository retains its lockfiles.
Check scripts generate a missing local lock once and then use `--locked`.
To refresh an existing resolution, run `cargo update`.

Release checks compile the packaged crates and verify a registry-only consumer.
See [licensing](licensing.md) for Apache-2.0 and retained third-party notices.
