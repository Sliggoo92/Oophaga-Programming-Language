#!/bin/sh
# Installs Oophaga for the current user. No administrator rights needed.
#
# From an unpacked download:   ./install.sh
# Straight from GitHub:        curl -fsSL <url of this file> | OOPHAGA_REPO=owner/name sh
# To remove it:                rm -rf ~/.local/share/oophaga ~/.local/bin/oophaga
set -eu

home="${OOPHAGA_HOME:-$HOME/.local/share/oophaga}"
bin="${OOPHAGA_BIN:-$HOME/.local/bin}"
here=$(CDPATH= cd -- "$(dirname -- "$0")" 2>/dev/null && pwd || echo .)

if [ ! -x "$here/oophaga" ]; then
    : "${OOPHAGA_REPO:?run this from the unpacked download, or set OOPHAGA_REPO=owner/name}"
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) name=linux-x86_64 ;;
        Darwin-arm64) name=macos-arm64 ;;
        Darwin-x86_64) name=macos-x86_64 ;;
        *) echo "There is no ready-made download for this system yet." >&2; exit 1 ;;
    esac
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading Oophaga for $name..."
    curl -fSL "https://github.com/$OOPHAGA_REPO/releases/latest/download/oophaga-$name.tar.xz" -o "$tmp/o.tar.xz"
    tar -xJf "$tmp/o.tar.xz" -C "$tmp"
    here="$tmp/oophaga-$name"
fi

echo "Installing to $home..."
rm -rf "$home"
mkdir -p "$home" "$bin"
cp -R "$here/." "$home/"
# macOS marks downloaded programs; clear that so they can run.
[ "$(uname -s)" = Darwin ] && xattr -dr com.apple.quarantine "$home" 2>/dev/null || true
ln -sf "$home/oophaga" "$bin/oophaga"

case ":$PATH:" in
    *":$bin:"*) ;;
    *)
        case "${SHELL:-}" in
            */zsh) rc="$HOME/.zshrc" ;;
            */bash) rc="$HOME/.bashrc" ;;
            *) rc="$HOME/.profile" ;;
        esac
        printf '\nexport PATH="%s:$PATH"\n' "$bin" >> "$rc"
        echo "Added $bin to PATH in $rc. Open a new terminal to use it."
        ;;
esac
"$bin/oophaga" --version
echo "Done. Try: oophaga $home/examples/hello.ooph"
