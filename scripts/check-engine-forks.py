"""Verify exact engine versions and source identity in the declared source mode."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tomllib
sys.path.insert(0, str(Path(__file__).resolve().parent / "ci"))
from library_lockfiles import ensure_library_lockfiles


def run(*args, **kwargs):
    kwargs.setdefault("encoding", "utf-8")
    return subprocess.run(args, check=True, text=True, **kwargs)


def output(*args, **kwargs):
    return run(*args, stdout=subprocess.PIPE, **kwargs).stdout.strip()


def build_environment():
    root = Path(__file__).resolve().parents[1]
    metadata = json.loads(output("cargo", "metadata", "--no-deps", "--format-version", "1", cwd=root))
    return {
        "CARGO_HOME": Path(os.environ.get("CARGO_HOME") or Path.home() / ".cargo").resolve(),
        "CARGO_TARGET_DIR": Path(metadata["target_directory"]).resolve(),
    }


def test_fork(fork, directory, target, android):
    development = fork.get("path") is not None
    if development:
        assert directory.is_dir(), directory
    elif not directory.exists():
        run("git", "init", "--quiet", str(directory))
        run("git", "-C", str(directory), "remote", "add", "origin", fork["git"])
    elif not development:
        assert not output("git", "-C", str(directory), "status", "--porcelain"), directory
    assert output("git", "-C", str(directory), "remote", "get-url", "origin").rstrip("/").removesuffix(".git") == fork["git"].rstrip("/").removesuffix(".git")
    if not development:
        available = subprocess.run(
            ["git", "-C", str(directory), "cat-file", "-e", fork["rev"] + "^{commit}"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        if available.returncode:
            run("git", "-C", str(directory), "fetch", "--depth", "1", "origin", fork["rev"])
        run("git", "-C", str(directory), "checkout", "--detach", fork["rev"])
    manifest = str(directory / "Cargo.toml")
    # Each independent engine owns its Cargo configuration and normal target.
    metadata = json.loads(output("cargo", "metadata", "--no-deps", "--format-version", "1", cwd=directory))
    engine_target = Path(metadata["target_directory"]).resolve()
    # Engine libraries also omit locks. Prepare only the explicitly requested
    # engine workspace before its locked tests, without widening Glory defaults.
    if not (Path(metadata["workspace_root"]) / "Cargo.lock").exists():
        run("cargo", "--config", 'resolver.incompatible-rust-versions="fallback"',
            "generate-lockfile", "--manifest-path", manifest, cwd=directory)
    for arguments in [fork["tests"], *fork.get("extra_tests", [])]:
        run("cargo", "test", "--locked", "--manifest-path", manifest, *arguments, cwd=directory)
    for index, source in enumerate(fork.get("rustc_tests", [])):
        engine_target.mkdir(parents=True, exist_ok=True)
        executable = engine_target / f"{fork['name']}-standalone-{index}{'.exe' if os.name == 'nt' else ''}"
        run("rustc", "--edition", "2024", "--test", str(directory / source), "-o", str(executable))
        run(str(executable))
    if sys.platform == "darwin":
        for arguments in fork.get("apple_checks", []):
            run("cargo", "check", "--locked", "--manifest-path", manifest, *arguments, cwd=directory)
    if android:
        for arguments in fork.get("android_checks", []):
            run("cargo", "check", "--locked", "--manifest-path", manifest, *arguments, cwd=directory)
    if not development:
        assert not output("git", "-C", str(directory), "status", "--porcelain"), directory


def registry_archive_path(package_root, name, version):
    # Metadata supplies the actual Cargo source directory even when CARGO_HOME
    # is unset/empty or a child tool changed its environment temporarily.
    assert package_root.parent.parent.name == "src", package_root
    return package_root.parent.parent.parent / "cache" / package_root.parent.name / f"{name}-{version}.crate"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test", action="store_true", help="also run engine unit tests in separate Git checkouts under the D: build root")
    parser.add_argument("--android", action="store_true", help="with --test, also check native/game Activity targets using an explicitly installed NDK")
    options = parser.parse_args()
    if options.android and not options.test:
        parser.error("--android requires --test")
    paths = build_environment()
    root = Path(__file__).resolve().parents[1]
    ensure_library_lockfiles(root)
    record = json.loads((root / "docs/engine-forks.json").read_text(encoding="utf-8"))
    metadata = json.loads(output("cargo", "metadata", "--locked", "--all-features", "--format-version", "1", "--manifest-path", str(root / "Cargo.toml")))
    assert Path(metadata["target_directory"]).resolve() == paths["CARGO_TARGET_DIR"]
    development = record.get("source_mode") == "sibling-development"
    members = set(metadata["workspace_members"])
    member_names = {package["name"] for package in metadata["packages"] if package["id"] in members}
    assert member_names == {
        "glory", "glory-runtime-types", "glory-style", "glory-render", "glory-native-io", "glory-core", "glory-resource",
        "glory-i18n", "glory-routing", "glory-ui", "glory-html", "glory-web", "glory-ssr", "glory-apace",
        "glory-salvo", "glory-view-macros", "glory-wry", "glory-href",
    }, member_names
    compiler = next(package for package in metadata["packages"] if package["name"] == "glory-view-macros")
    assert any("proc-macro" in target["kind"] for target in compiler["targets"])
    for features in ([], ["--features", "web"]):
        graph = output("cargo", "tree", "--locked", "-p", "glory", "--no-default-features", *features,
                       "--edges", "normal,build", "--prefix", "none", "--manifest-path", str(root / "Cargo.toml"))
        assert "glory-view-macros" not in graph, "runtime graph acquired the optional display compiler"
    # All native renderer crates must import the same style types. Wry can
    # independently use registry selectors and servo_arc through dom_query.
    if any(fork["name"] == "stylot" for fork in record["forks"]):
        packages_by_id = {pkg["id"]: pkg for pkg in metadata["packages"]}
        nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}

        def package_id(name):
            result, = (key for key, pkg in packages_by_id.items() if pkg["name"] == name)
            return result

        def dependency(parent, alias):
            result, = (dep["pkg"] for dep in nodes[parent]["deps"] if dep["name"] == alias)
            return result

        style = package_id("stylot")
        for name in ("glory-apace", "apace-dom", "apace-paint", "apace-stylo-takia"):
            assert dependency(package_id(name), "style") == style, name
        for alias in ("selectors", "style_traits"):
            shared = dependency(style, alias)
            assert dependency(package_id("apace-dom"), alias) == shared, alias
            assert packages_by_id[shared]["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        traits = dependency(style, "style_traits")
        assert dependency(traits, "selectors") == dependency(style, "selectors")
        for alias, upstream in (("stylo_atoms", "stylo_atoms"), ("malloc_size_of", "stylo_malloc_size_of")):
            shared = dependency(traits, alias)
            wrapper = dependency(style, alias)
            assert dependency(wrapper, upstream) == shared, alias
        arc = dependency(style, "servo_arc")
        assert packages_by_id[arc]["name"] == "servo_arc"
        assert packages_by_id[arc]["source"] == "registry+https://github.com/rust-lang/crates.io-index"
        for alias in ("selectors", "style_traits", "to_shmem"):
            consumer = dependency(style, alias)
            assert dependency(consumer, "servo_arc") == arc, alias
    lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
    for fork in record["forks"]:
        assert len(fork["rev"]) == 40 and all(c in "0123456789abcdef" for c in fork["rev"])
        local = development and fork.get("path") is not None
        if local:
            directory = (root / fork["path"]).resolve()
            assert Path(output("git", "-C", str(directory), "rev-parse", "--show-toplevel")).resolve() == directory
            checkout_rev = fork.get("checkout_rev", fork["rev"])
            assert len(checkout_rev) == 40 and all(c in "0123456789abcdef" for c in checkout_rev)
            run("git", "-C", str(directory), "merge-base", "--is-ancestor", checkout_rev, "HEAD")
        source = None if local else "registry+https://github.com/rust-lang/crates.io-index"
        for name in fork["packages"]:
            version = fork.get("versions", {}).get(name, fork["version"])
            allowed = {version, *fork.get("auxiliary_versions", {}).get(name, [])}
            named = [package for package in metadata["packages"] if package["name"] == name]
            assert all(package["version"] in allowed for package in named), (name, named)
            resolved = [package for package in named if package["version"] == version]
            assert len(resolved) == 1 and resolved[0]["source"] == source, (name, resolved)
            assert resolved[0]["version"] == version, (name, resolved[0]["version"], version)
            locked = [package for package in lock["package"] if package["name"] == name and package["version"] == version]
            assert len(locked) == 1 and locked[0].get("source") == source, (name, locked)
            assert locked[0]["version"] == version, (name, locked)
            if local:
                expected_root = (root / fork["path"]).resolve()
                assert Path(resolved[0]["manifest_path"]).resolve().is_relative_to(expected_root), (name, resolved)
                continue
            assert len(locked[0].get("checksum", "")) == 64, (name, locked)
            archive_root = Path(resolved[0]["manifest_path"]).parent
            vcs = json.loads((archive_root / ".cargo_vcs_info.json").read_text(encoding="utf-8"))
            expected_revision = fork.get("revisions", {}).get(name, fork["rev"])
            assert vcs["git"]["sha1"] == expected_revision, (name, vcs, expected_revision)
            archive = registry_archive_path(archive_root, name, version)
            assert hashlib.sha256(archive.read_bytes()).hexdigest() == locked[0]["checksum"], name
        if options.test:
            directory = (root / fork["path"]).resolve() if local else paths["CARGO_TARGET_DIR"] / "verification" / "engine-forks" / fork["name"]
            directory.parent.mkdir(parents=True, exist_ok=True)
            test_source = dict(fork)
            if not local:
                test_source.pop("path", None)
            test_fork(test_source, directory, paths["CARGO_TARGET_DIR"], options.android)
    retired = {"glory-apace-dom", "glory-apace-traits", "glory-apace-paint", "glory-apace-shell", "glory-takia", "glory-stylo-takia"}
    for lockfile in (
        root / "Cargo.lock",
        root / "examples/semantic-web/Cargo.lock",
        root / "examples/counter/Cargo.lock",
        root / "examples/mobile/Cargo.lock",
    ):
        packages = tomllib.loads(lockfile.read_text(encoding="utf-8"))["package"]
        assert not retired.intersection(package["name"] for package in packages), lockfile
        for fork in record["forks"]:
            expected = None if development and fork.get("path") is not None else "registry+https://github.com/rust-lang/crates.io-index"
            for package in packages:
                if package["name"] in fork["packages"]:
                    assert package.get("source") == expected, (lockfile, package)
                    version = fork.get("versions", {}).get(package["name"], fork["version"])
                    allowed = {version, *fork.get("auxiliary_versions", {}).get(package["name"], [])}
                    assert package["version"] in allowed, (lockfile, package)
        legacy = {"blitz-dom", "blitz-traits", "blitz-paint", "blitz-shell", "stylo_taffy", "taffy", "winit", "winit-core"}
        assert not legacy.intersection(package["name"] for package in packages), lockfile
        assert not any(package["name"].startswith(("winit-", "glory-blitz", "blitz-")) for package in packages), lockfile
    assert not (root / "vendor").exists(), "Engine sources belong in the organization forks"
    print(f"Verified {len(record['forks'])} engine families ({record.get('source_mode', 'published-registry')}) with exact versions and source identity; {sum(len(fork['packages']) for fork in record['forks'])} engine/platform packages with one shared type identity; {len(member_names)} Glory workspace crates.")


if __name__ == "__main__":
    main()
