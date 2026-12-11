"""Git consumers must not inherit checkout-only engine paths."""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]

class GitConsumerTests(unittest.TestCase):
    def test_engine_paths_are_local_patches_not_library_dependencies(self):
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        browser = tomllib.loads((ROOT / 'apps/browser/Cargo.toml').read_text(encoding='utf-8'))
        local = tomllib.loads((ROOT / '.cargo/config.toml').read_text(encoding='utf-8'))
        workspace_dependencies = manifest['workspace']['dependencies']
        browser_dependencies = browser['dependencies']
        for name, patch in local['patch']['crates-io'].items():
            with self.subTest(name=name):
                self.assertTrue(patch['path'].startswith('../'))
                declarations = [dependencies[name] for dependencies in
                                (workspace_dependencies, browser_dependencies) if name in dependencies]
                self.assertTrue(declarations)
                for dependency in declarations:
                    version = dependency
                    if isinstance(dependency, dict):
                        self.assertNotIn('path', dependency)
                        version = dependency['version']
                    self.assertTrue(version.startswith('='))

if __name__ == '__main__':
    unittest.main()
