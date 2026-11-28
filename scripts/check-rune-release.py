#!/usr/bin/env python3
"""Validate the exact Rune archive/checksum pair before release publication."""
import hashlib
import re
import sys
import tarfile
from pathlib import Path


def validate(root: Path, version: str, commit: str) -> str:
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", version):
        raise ValueError("invalid Rune release version")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Rune source must be a full commit ID")
    name = f"mitsuro-desktop-{version}-linux-x86_64-{commit[:12]}.tar.gz"
    archives = list(root.rglob(name))
    manifests = list(root.rglob(name + ".sha256"))
    if len(archives) != 1 or len(manifests) != 1:
        raise ValueError("expected exactly one Rune archive and checksum for this version/commit")
    archive, manifest = archives[0], manifests[0]
    if archive.is_symlink() or manifest.is_symlink() or not archive.is_file() or not manifest.is_file():
        raise ValueError("Rune assets must be regular files")
    if archive.parent != manifest.parent or manifest.stat().st_size > 1024:
        raise ValueError("Rune checksum must be bounded and alongside its archive")
    digest = hashlib.sha256()
    with archive.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    if manifest.read_bytes() != f"{digest.hexdigest()}  {name}\n".encode():
        raise ValueError("Rune checksum or archive filename does not match")
    with tarfile.open(archive, "r:gz") as bundle:
        members = bundle.getmembers()
        if sorted(m.name for m in members) != ["mitsuro", "mitsuro-desktop"]:
            raise ValueError("expected just the Rune executable and sibling server CLI")
        if not all(m.isfile() and m.size > 0 and m.mode == 0o755 for m in members):
            raise ValueError("expected non-empty regular executables")
    return name


if __name__ == "__main__":
    try:
        if len(sys.argv) != 4:
            raise ValueError("usage: check-rune-release.py ARTIFACT_DIR VERSION FULL_COMMIT")
        print(validate(Path(sys.argv[1]), sys.argv[2], sys.argv[3]))
    except (ValueError, OSError) as error:
        sys.exit(str(error))
