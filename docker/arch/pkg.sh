#!/bin/sh
set -eu

if [ -n "$(git status --porcelain)" ]; then
  echo "make pkg builds the committed HEAD; commit or stash these first:" >&2
  git status --short >&2
  exit 1
fi

commit=$(git rev-parse HEAD)
out=/workspace/target/pkg
mkdir -p "$out"
rm -f "$out"/PKGBUILD "$out"/*.pkg.tar.zst
sed "s|^source=.*|source=(\"\$_name::git+file:///workspace#commit=$commit\")|" \
  packaging/arch/PKGBUILD > "$out/PKGBUILD"
grep -q "file:///workspace#commit=$commit" "$out/PKGBUILD"

cd "$out"
echo "== namcap PKGBUILD"
namcap PKGBUILD
BUILDDIR=/tmp/build SRCDEST=/tmp/src PKGDEST="$out" \
  makepkg --syncdeps --cleanbuild --noconfirm

pkg=$(ls "$out"/querion-git-[0-9]*.pkg.tar.zst)
echo "== namcap $(basename "$pkg")"
namcap "$pkg"

sudo pacman -U --noconfirm "$pkg"
echo "== desktop-file-validate"
desktop-file-validate /usr/share/applications/querion.desktop

status=0
querion --bogus 2>/tmp/start.err || status=$?
if [ "$status" -ne 2 ] || ! grep -qx 'usage: querion \[--\] \[FILE\]' /tmp/start.err; then
  echo "the installed querion did not start: exit $status" >&2
  cat /tmp/start.err >&2
  exit 1
fi
echo "== installed querion starts: exit 2 with the usage line"
if ! /usr/bin/querion-db < /dev/null; then
  echo "the installed querion-db did not start" >&2
  exit 1
fi
echo "== installed querion-db starts and ends with its stdin"
echo "== package: target/pkg/$(basename "$pkg")"
