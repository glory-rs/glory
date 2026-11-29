"""Git consumers must not inherit checkout-only engine paths."""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]

class GitConsumerTests(unittest.TestCase):
    def test_engine_paths_are_local_patches_not_library_dependencies(self):
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        local = tomllib.loads((ROOT / '.cargo/config.toml').read_text(encoding='utf-8'))
        for name, patch in local['patch']['crates-io'].items():
            dependency = manifest['workspace']['dependencies'][name]
            self.assertNotIn('path', dependency if isinstance(dependency, dict) else {})
            version = dependency['version'] if isinstance(dependency, dict) else dependency
            self.assertTrue(version.startswith('='), name)
            self.assertTrue(patch['path'].startswith('../'), name)

if __name__ == '__main__':
    unittest.main()
