#!/usr/bin/env bash
# Cuts the Seti-UI, Devicons and codicon blocks out of Symbols Nerd Font
# Mono into crates/querion-render/fonts. Needs curl, tar, sha256sum and docker;
# pyftsubset runs in a throwaway python container.
set -euo pipefail

version=v3.5.1
archive=NerdFontsSymbolsOnly.tar.xz
sha256=01172f37db8543edb102e5cb5c64101c9f4686630804d49b419aa07b23a69996
url="https://github.com/ryanoasis/nerd-fonts/releases/download/$version/$archive"
source_font=SymbolsNerdFontMono-Regular.ttf
subset_font=SymbolsNerdFontMono-Icons.ttf
unicodes=U+E5FA-E6BB,U+E700-E958,U+EA60-EC84
fonttools=4.60.1
python_image=python:3.13-slim
codicons_license_url=https://raw.githubusercontent.com/microsoft/vscode-codicons/v0.0.45/LICENSE
codicons_license_sha256=af5e030844efddbc7ab00dcfea8b019703753d4d9f5172d727c533a492aec665
seti_license_url=https://raw.githubusercontent.com/jesseweed/seti-ui/2d6c5e68b4ded73c92dac291845ee44e1182d511/LICENSE.md
seti_license_sha256=d4d2d888c6a0a220a7b0e2d6013cf37539b0e05ef937002b3b33bdb364575b88
devicons_license_url=https://raw.githubusercontent.com/vorillaz/devicons/ed0c56720767431c55ed56ec5abe94bee9b791c5/LICENSE
devicons_license_sha256=508a77d2e7b51d98adeed32648ad124b7b30241a8e70b2e72c99f92d8e5874d1

root=$(cd "$(dirname "$0")/.." && pwd)
fonts="$root/crates/querion-render/fonts"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

curl -fsSL -o "$work/$archive" "$url"
echo "$sha256  $work/$archive" | sha256sum -c -
curl -fsSL -o "$work/Codicons-LICENSE" "$codicons_license_url"
echo "$codicons_license_sha256  $work/Codicons-LICENSE" | sha256sum -c -
curl -fsSL -o "$work/SetiUI-LICENSE" "$seti_license_url"
echo "$seti_license_sha256  $work/SetiUI-LICENSE" | sha256sum -c -
curl -fsSL -o "$work/Devicons-LICENSE" "$devicons_license_url"
echo "$devicons_license_sha256  $work/Devicons-LICENSE" | sha256sum -c -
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
cp "$work/SetiUI-LICENSE" "$fonts/SetiUI-LICENSE"
cp "$work/Devicons-LICENSE" "$fonts/Devicons-LICENSE"

sha256sum "$work/src/$source_font" "$fonts/$subset_font"
stat -c '%s bytes %n' "$fonts/$subset_font"
