#!/bin/bash
# Build jobs call this from an exact checkout, after the locked Cargo build.
set -euo pipefail
bin_dir=$1
out=$2
version=$(python3 -c 'import tomllib; print(tomllib.load(open("apps/desktop/rune/Cargo.toml", "rb"))["package"]["version"])')
commit=$(git rev-parse HEAD)
name="mitsuro-desktop-$version-linux-x86_64-${commit:0:12}.tar.gz"
mkdir -p "$out"
for bin in mitsuro mitsuro-desktop; do
    test -f "$bin_dir/$bin" && test ! -L "$bin_dir/$bin" && test -x "$bin_dir/$bin" || exit 1
done
tar --owner=0 --group=0 --mtime=@0 --mode=0755 -czf "$out/$name" -C "$bin_dir" mitsuro mitsuro-desktop
(cd "$out" && sha256sum "$name" > "$name.sha256")
python3 scripts/check-rune-release.py "$out" "$version" "$commit"
