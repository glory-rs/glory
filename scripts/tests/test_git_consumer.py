"""Git consumers must not inherit checkout-only engine paths."""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[2]

class GitConsumerTests(unittest.TestCase):
    def test_engine_dependencies_use_exact_registry_versions(self):
        manifest = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))
        browser = tomllib.loads((ROOT / 'apps/browser/Cargo.toml').read_text(encoding='utf-8'))
        config = ROOT / '.cargo/config.toml'
        if config.exists():
            local = tomllib.loads(config.read_text(encoding='utf-8'))
            self.assertFalse(local.get('patch', {}).get('crates-io'))
        expected = {
            'apace-dom', 'apace-html', 'apace-net', 'apace-paint', 'apace-shell',
            'apace-traits', 'apace-accesskit-adapter', 'wingy', 'style',
        }
        workspace = manifest['workspace']['dependencies']
        app = browser['dependencies']
        self.assertTrue(expected <= workspace.keys() | app.keys())
        for declarations in (workspace, app):
            for name in expected & declarations.keys():
                with self.subTest(name=name):
                    dependency = declarations[name]
                    if isinstance(dependency, dict):
                        self.assertNotIn('path', dependency)
                        self.assertNotIn('git', dependency)
                        dependency = dependency['version']
                    self.assertTrue(dependency.startswith('='))


if __name__ == '__main__':
    unittest.main()
