#!/bin/sh
# Install the xabraw AppImage into ~/.local/bin.
# Audit it before running: the file is this same install.sh in the repo.
set -eu

version=0.0.22
name=xabraw-$version-x86_64.AppImage
url=https://github.com/luizpro/xabraw/releases/download/v$version/$name

mkdir -p "$HOME/.local/bin"
curl -L -o "$HOME/.local/bin/xabraw" "$url"
chmod +x "$HOME/.local/bin/xabraw"

echo "installed $name to $HOME/.local/bin/xabraw"
