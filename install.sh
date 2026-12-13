#!/bin/sh
# Installs networkquality on Linux:
#
#     curl -fsSL https://github.com/metinata/networkquality/releases/latest/download/install.sh | sh
#
# Downloads the latest release for this machine (x86_64 or ARM64), checks its
# SHA-256 checksum, and puts networkquality in ~/.local/bin, or in
# /usr/local/bin when run as root. The program is static, so it runs on any
# distribution. Run this again to update.
#
# Everything happens in main, called on the last line, so that a download of
# this script that stops halfway runs nothing.

set -eu

release=https://github.com/metinata/networkquality/releases/latest/download

fail() {
    echo "networkquality install: $*" >&2
    exit 1
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --https-only -O "$2" "$1"
    else
        fail "curl or wget is needed to download networkquality."
    fi
}

main() {
    [ "$(uname -s)" = Linux ] || fail "this installer is for Linux. On Windows, use install.ps1."
    case $(uname -m) in
        x86_64 | amd64) arch=x86_64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) fail "networkquality needs a 64-bit x86 or ARM processor, not $(uname -m)." ;;
    esac
    command -v sha256sum >/dev/null 2>&1 || fail "sha256sum is needed to check the download."
    name="networkquality-$arch-unknown-linux-musl.tar.gz"
    if [ "$(id -u)" -eq 0 ]; then
        dir=/usr/local/bin
    else
        dir="$HOME/.local/bin"
    fi

    temp=$(mktemp -d)
    trap 'rm -rf "$temp"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    echo "Downloading $name"
    download "$release/$name" "$temp/$name"
    download "$release/$name.sha256" "$temp/$name.sha256"
    expected=$(cut -d ' ' -f 1 "$temp/$name.sha256")
    actual=$(sha256sum "$temp/$name" | cut -d ' ' -f 1)
    [ "$actual" = "$expected" ] ||
        fail "the download is damaged: its SHA-256 is $actual, but the release says $expected."

    tar -xzf "$temp/$name" -C "$temp" networkquality
    mkdir -p "$dir"
    # A new file and a rename: a test that is running keeps the old program.
    cp "$temp/networkquality" "$dir/.networkquality.new"
    chmod 755 "$dir/.networkquality.new"
    mv -f "$dir/.networkquality.new" "$dir/networkquality"

    echo "Installed $("$dir/networkquality" --version) in $dir"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *)
            echo "$dir is not on your PATH: run networkquality as $dir/networkquality,"
            echo "or add $dir to your PATH. Many distributions add ~/.local/bin at the next login."
            ;;
    esac
    echo 'Run "networkquality" to test your connection, or "networkquality --help" for the options.'
}

main "$@"
