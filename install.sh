#!/bin/sh
set -eu

REPO="${PDF_STRUCTURE_REPO:-HarryWang29/pdf-structure-rs}"
install_dir=${INSTALL_DIR:-"$HOME/.local/bin"}
share_dir="$HOME/.local/share/pdf-structure"

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

case "$(uname -s):$(uname -m)" in
    Darwin:arm64) target=aarch64-apple-darwin ;;
    Darwin:x86_64) target=x86_64-apple-darwin ;;
    Linux:aarch64|Linux:arm64) target=aarch64-unknown-linux-gnu ;;
    Linux:x86_64) target=x86_64-unknown-linux-gnu ;;
    *) fail 'Unsupported platform. On Windows, use install.ps1.' ;;
esac

releases="https://github.com/$REPO/releases"
latest=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$releases/latest")
case "$latest" in
    "$releases"/tag/v*) tag=${latest##*/} ;;
    *) fail "Could not find the latest release of $REPO" ;;
esac
case "$tag" in
    *[!a-zA-Z0-9._-]*) fail "Invalid release tag: $tag" ;;
esac

asset="pdf-structure-$tag-$target.tar.gz"
release="$releases/download/$tag"
binary="$share_dir/$tag/pdf-structure"
mkdir -p "$share_dir" "$install_dir"
if [ ! -x "$binary" ]; then
    stage=$(mktemp -d "$share_dir/.download.XXXXXX")
    trap 'rm -rf "$stage"' 0
    trap 'exit 1' HUP INT TERM

    printf 'Downloading %s\n' "$asset" >&2
    curl -fsSL "$release/SHA256SUMS" -o "$stage/SHA256SUMS"
    curl -fsSL "$release/$asset" -o "$stage/$asset"
    expected=$(awk -v asset="$asset" '
        $2 == asset || $2 == "*" asset { count++; hash = $1 }
        END {
            if (count != 1 || length(hash) != 64 || hash !~ /^[[:xdigit:]]+$/) exit 1
            print tolower(hash)
        }
    ' "$stage/SHA256SUMS") || fail "Missing or invalid SHA-256 for $asset"
    if command -v sha256sum >/dev/null 2>&1; then
        actual=$(sha256sum < "$stage/$asset")
    else
        actual=$(shasum -a 256 < "$stage/$asset")
    fi
    [ "${actual%% *}" = "$expected" ] || fail "SHA-256 mismatch for $asset"

    mkdir "$stage/$tag"
    tar -xzf "$stage/$asset" -C "$stage/$tag"
    [ -x "$stage/$tag/pdf-structure" ] || fail "Missing executable in $asset"
    if ! mv "$stage/$tag" "$share_dir" 2>/dev/null && [ ! -x "$binary" ]; then
        fail "Could not place the executable in $share_dir/$tag"
    fi
fi

link="$install_dir/pdf-structure"
if [ -d "$link" ] && [ ! -L "$link" ]; then
    fail "$link is a directory"
fi
ln -sfn "$binary" "$link"
printf 'Installed %s\n' "$link" >&2
