#!/bin/sh
set -eu

VERSION="0.1.0"
REPO="${PDF_STRUCTURE_REPO:-HarryWang29/pdf-structure-rs}"

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

if [ -n "${PDF_STRUCTURE_BIN:-}" ] && [ -f "$PDF_STRUCTURE_BIN" ] && [ -x "$PDF_STRUCTURE_BIN" ]; then
    case "$PDF_STRUCTURE_BIN" in
        */*) exec "$PDF_STRUCTURE_BIN" "$@" ;;
        *) exec "./$PDF_STRUCTURE_BIN" "$@" ;;
    esac
fi
if installed=$(command -v pdf-structure 2>/dev/null) &&
    [ "$("$installed" --version 2>/dev/null)" = "pdf-structure $VERSION" ]; then
    exec "$installed" "$@"
fi

cache_dir=${PDF_STRUCTURE_CACHE_DIR:-"$HOME/.cache/pdf-structure"}
version_dir="v$VERSION"
bin_dir="$cache_dir/bin"
binary="$bin_dir/$version_dir/pdf-structure"
if [ -x "$binary" ]; then
    exec "$binary" "$@"
fi

case "$(uname -s):$(uname -m)" in
    Darwin:arm64) target=aarch64-apple-darwin ;;
    Darwin:x86_64) target=x86_64-apple-darwin ;;
    Linux:aarch64|Linux:arm64) target=aarch64-unknown-linux-gnu ;;
    Linux:x86_64) target=x86_64-unknown-linux-gnu ;;
    *) fail 'Unsupported platform. On Windows, use run.ps1.' ;;
esac

asset="pdf-structure-$version_dir-$target.tar.gz"
release="https://github.com/$REPO/releases/download/$version_dir"
mkdir -p "$bin_dir"
stage=$(mktemp -d "$bin_dir/.download.XXXXXX")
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

mkdir "$stage/$version_dir"
tar -xzf "$stage/$asset" -C "$stage/$version_dir"
[ -x "$stage/$version_dir/pdf-structure" ] || fail "Missing executable in $asset"
if ! mv "$stage/$version_dir" "$bin_dir" 2>/dev/null && [ ! -x "$binary" ]; then
    fail "Could not place the executable in $bin_dir/$version_dir"
fi
rm -rf "$stage"
trap - 0 HUP INT TERM
exec "$binary" "$@"
