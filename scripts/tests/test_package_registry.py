"""Exercise the pre-upload path with real Cargo and unpublished dependencies."""
from contextlib import nullcontext, redirect_stdout
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "ci"))
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import release
from package_registry import staged_registry


class PackageRegistryTests(unittest.TestCase):
    def test_unpublished_dependencies_are_compiled_and_match_the_upload(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve() / "product"
            root.mkdir()
            dependencies = {
                "demo-base": '[dev-dependencies]\ndemo-later={version="=1.0.0", path="../demo-later"}\n',
                "demo-app": '[dependencies]\ndemo-base={version="=1.0.0", path="../demo-base"}\n',
                "demo-later": "",
            }
            for name, deps in dependencies.items():
                package = root / name
                (package / "src").mkdir(parents=True)
                (package / "Cargo.toml").write_text(
                    f'[package]\nname="{name}"\nversion="1.0.0"\nedition="2021"\n'
                    'repository="https://github.com/example/demo"\n' + deps)
                (package / "src/lib.rs").write_text("pub fn value() -> u32 { "
                    + ("demo_base::value()" if name == "demo-app" else "42") + " }")
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["demo-*"]\nresolver="2"\n'
                                            '[workspace.package]\nversion="1.0.0"\n')
            (root / ".gitignore").write_text("/target\n/Cargo.lock\n")
            (root / "release.json").write_text(json.dumps({"repository": "example/demo",
                "allowed_prefixes": ["demo"], "packages": list(dependencies)}))
            (root / "releases").mkdir()
            (root / "releases/1.0.0.md").write_text("Release")
            for args in [["init"], ["add", "."], ["-c", "user.name=Fixture", "-c",
                        "user.email=fixture@example.org", "commit", "-m", "release"],
                        ["tag", "v1.0.0"], ["remote", "add", "origin", str(root)]]:
                subprocess.run(["git", *args], cwd=root, check=True, capture_output=True)

            # No remote packages exist. The second crate can build only from
            # the first crate's verified archive served by the preview index.
            empty = Path(directory) / "empty"
            empty.mkdir()
            upstream = ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=empty))
            self.addCleanup(upstream.server_close)
            threading.Thread(target=upstream.serve_forever, daemon=True).start()
            self.addCleanup(upstream.shutdown)
            origin = f"http://127.0.0.1:{upstream.server_port}"
            proof_dir = Path(directory) / "proof"
            staged_files = Path(directory) / "staged"
            args = ["release.py", "--verify-packages", "--tag", "v1.0.0", "--verification-dir", str(proof_dir)]
            with staged_registry(origin, origin) as (flags, stage):
                def save_to_registry(archive, index, checksum):
                    self.assertTrue((index.parents[1] / archive.stem / "src/lib.rs").is_file())
                    stage(archive, index, checksum)
                    # A second sparse source simulates the registry as each
                    # package becomes visible during the real publication loop.
                    destination = staged_files / archive.name
                    shutil.copytree(index, destination)
                    shutil.copyfile(archive, destination / archive.name)
                preview = nullcontext((flags, save_to_registry))
                with patch.object(release, "ROOT", root), patch.object(sys, "argv", args), \
                     patch.object(release, "registry_version", return_value=None), \
                     patch.dict(os.environ, {"RUSTUP_TOOLCHAIN": "1.99.0"}), \
                     patch.object(release, "staged_registry", return_value=preview), redirect_stdout(io.StringIO()):
                    release.main()
            (empty / "config.json").write_text(json.dumps({"dl": origin + "/{crate}-{version}.crate"}))
            flags = ["--config", 'source.crates-io.replace-with="fixture"',
                     "--config", f'source.fixture.registry="sparse+{origin}/"']
            with patch.object(release, "ROOT", root), patch.dict(os.environ, {"RUSTUP_TOOLCHAIN": "1.99.0"}):
                proof = json.loads((proof_dir / "verified.json").read_bytes())
                metadata = json.loads(release.run("cargo", "metadata", "--no-deps", "--format-version", "1", capture=True))
                owned = {p["name"]: p for p in metadata["packages"]}
                completed = set()
                for name, digest in proof["packages"].items():
                    command = ["cargo", "publish", "--no-verify", "--locked", "--registry", "crates-io",
                               *flags, "-p", name, *release.development_bootstrap(owned[name], owned, completed)]
                    archive = Path(metadata["build_directory"]) / "package/tmp-crate" / f"{name}-1.0.0.crate"
                    with patch.object(release, "publish", side_effect=lambda cmd, before_upload: before_upload()):
                        release.publish_verified(command, archive, digest, "v1.0.0", proof["commit"])
                        if not completed:
                            with self.assertRaisesRegex(SystemExit, "differs from verified package"):
                                release.publish_verified(command, archive, "0" * 64, "v1.0.0", proof["commit"])
                    completed.add(name)
                    shutil.copytree(staged_files / archive.name, empty, dirs_exist_ok=True)
