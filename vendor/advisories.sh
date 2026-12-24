#!/usr/bin/env bash
# Looks for known defects in the originals of the changed copies in vendor/.
#   advisories.sh CARGO_DENY
set -euo pipefail
deny=$1
root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The value of a key in [package].
of() {
    sed -n '/^\[package\]/,/^\[[^p]/p' "$2" | sed -n "s/^$1 *= *\"\(.*\)\".*/\1/p" | head -n 1
}

# check FOLDER: a program that needs exactly these versions from crates.io.
check() {
    local n=0 manifest name version
    rm -rf "$work/one"
    mkdir -p "$work/one/src"
    echo 'fn main() {}' > "$work/one/src/main.rs"
    printf '[package]\nname = "originals"\nversion = "0.0.0"\npublish = false\n[workspace]\n[dependencies]\n' \
        > "$work/one/Cargo.toml"
    for manifest in "$1"/*/Cargo.toml; do
        name=$(of name "$manifest")
        version=$(of version "$manifest")
        if [ -z "$name" ] || [ -z "$version" ]; then
            echo "$manifest: no name or version" >&2
            return 1
        fi
        echo "looking for $name $version"
        n=$((n + 1))
        echo "v$n = { package = \"$name\", version = \"=$version\" }" >> "$work/one/Cargo.toml"
    done
    # Finds nothing for a version that was withdrawn, and fails.
    cargo generate-lockfile --manifest-path "$work/one/Cargo.toml" || return 1
    "$deny" --manifest-path "$work/one/Cargo.toml" --config "$root/deny.toml" \
        check --allow advisory-not-detected advisories
}

# First whether it would find anything: a made-up copy of a version with a known defect.
mkdir -p "$work/bad/smallvec"
printf '[package]\nname = "smallvec"\nversion = "1.6.0"\n' > "$work/bad/smallvec/Cargo.toml"
if check "$work/bad" > "$work/bad.txt" 2>&1 || ! grep -q 'RUSTSEC-2021-0003' "$work/bad.txt"; then
    cat "$work/bad.txt"
    echo "The defect of the made-up copy was not found, so this check is of no use." >&2
    exit 1
fi
echo "the defect of the made-up copy was found"

check "$root/vendor"
