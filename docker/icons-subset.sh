#!/usr/bin/env bash
# Cuts the codicon block out of Symbols Nerd Font Mono into
# crates/glyph-render/fonts. Needs curl, tar, sha256sum and docker;
# pyftsubset runs in a throwaway python container.
set -euo pipefail

version=v3.5.1
archive=NerdFontsSymbolsOnly.tar.xz
sha256=01172f37db8543edb102e5cb5c64101c9f4686630804d49b419aa07b23a69996
url="https://github.com/ryanoasis/nerd-fonts/releases/download/$version/$archive"
source_font=SymbolsNerdFontMono-Regular.ttf
subset_font=SymbolsNerdFontMono-Codicons.ttf
unicodes=U+EA60-EC84
fonttools=4.60.1
python_image=python:3.13-slim
codicons_license_url=https://raw.githubusercontent.com/microsoft/vscode-codicons/v0.0.45/LICENSE
codicons_license_sha256=af5e030844efddbc7ab00dcfea8b019703753d4d9f5172d727c533a492aec665

root=$(cd "$(dirname "$0")/.." && pwd)
fonts="$root/crates/glyph-render/fonts"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl -fsSL -o "$work/$archive" "$url"
echo "$sha256  $work/$archive" | sha256sum -c -
curl -fsSL -o "$work/Codicons-LICENSE" "$codicons_license_url"
echo "$codicons_license_sha256  $work/Codicons-LICENSE" | sha256sum -c -
mkdir "$work/src"
tar -xJf "$work/$archive" -C "$work/src"

docker run --rm -u "$(id -u):$(id -g)" -e HOME=/tmp -v "$work:/work" "$python_image" sh -c "
    pip install --quiet --no-cache-dir --target /tmp/ft fonttools==$fonttools &&
    PYTHONPATH=/tmp/ft python -m fontTools.subset /work/src/$source_font \
        --unicodes=$unicodes --output-file=/work/$subset_font \
        --layout-features='*' --glyph-names --notdef-outline --name-IDs='*' \
        --name-legacy --name-languages='*'
"

cp "$work/$subset_font" "$fonts/$subset_font"
cp "$work/src/LICENSE" "$fonts/NerdFonts-LICENSE"
cp "$work/Codicons-LICENSE" "$fonts/Codicons-LICENSE"

sha256sum "$work/src/$source_font" "$fonts/$subset_font"
stat -c '%s bytes %n' "$fonts/$subset_font"
