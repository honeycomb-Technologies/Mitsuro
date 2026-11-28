"""Exercise the Linux packager with disposable files, not target/ or installed apps."""
import hashlib
import subprocess
import tarfile
import tempfile
import tomllib
import unittest
from pathlib import Path


class RunePackageTests(unittest.TestCase):
    def test_release_boundary(self):
        root = Path(__file__).resolve().parents[1]
        commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=root, text=True).strip()
        version = tomllib.loads((root/'apps/desktop/rune/Cargo.toml').read_text())['package']['version']
        with tempfile.TemporaryDirectory() as work:
            work = Path(work)
            for binary in ('mitsuro', 'mitsuro-desktop'):
                (work/binary).write_text(f'fixture for {binary}')
                (work/binary).chmod(0o755)
            out = work/'out'
            package = ['bash', 'scripts/package-rune-linux.sh', work, out]
            name = subprocess.check_output(package, cwd=root, text=True).strip()
            asset = out/name
            original = asset.read_bytes()
            subprocess.run(package, cwd=root, check=True, capture_output=True)
            self.assertEqual(original, asset.read_bytes())
            check = ['python3', 'scripts/check-rune-release.py', out, version, commit]
            def reject(command):
                self.assertNotEqual(subprocess.run(command, cwd=root, capture_output=True).returncode, 0)
            reject(check[:-1] + ['0' * 40])
            asset.write_bytes(original + b'corrupt')
            reject(check)
            with tarfile.open(asset, 'w:gz') as archive:
                archive.add(work/'mitsuro', arcname='mitsuro')
            (out/(name + '.sha256')).write_text(f'{hashlib.sha256(asset.read_bytes()).hexdigest()}  {name}\n')
            reject(check)
            (work/'mitsuro-desktop').unlink()
            (work/'mitsuro-desktop').symlink_to(work/'mitsuro')
            reject(package)
