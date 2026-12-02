#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")"
project_dir="$(pwd -P)"
dist_dir="$project_dir/dist"
app="$dist_dir/Mouse Tail.app"
target_dir="$project_dir/target"

if [[ "$(uname -s)" != Darwin ]]; then
    echo "Build Mouse Tail on a Mac with Rust and the Xcode Command Line Tools installed." >&2
    exit 1
fi

cargo build --manifest-path "$project_dir/Cargo.toml" --target-dir "$target_dir" --locked --release --bin mouse-tail

mkdir -p "$dist_dir"
staging_dir="$(mktemp -d "$dist_dir/.bundle.XXXXXX")"
trap 'rm -rf "$staging_dir"' EXIT
staged_app="$staging_dir/Mouse Tail.app"
mkdir -p "$staged_app/Contents/MacOS" "$staged_app/Contents/Resources"
install -m 644 "$project_dir/assets/MouseTail.icns" "$staged_app/Contents/Resources/MouseTail.icns"
install -m 755 "$target_dir/release/mouse-tail" "$staged_app/Contents/MacOS/mouse-tail"
install -m 644 "$project_dir/Info.plist" "$staged_app/Contents/Info.plist"
plutil -lint "$staged_app/Contents/Info.plist"
codesign --force --sign - "$staged_app"
codesign --verify --strict "$staged_app"

if [[ -e "$app" ]]; then
    mv "$app" "$staging_dir/previous.app"
fi
if ! mv "$staged_app" "$app"; then
    if [[ -d "$staging_dir/previous.app" ]]; then
        mv "$staging_dir/previous.app" "$app"
    fi
    exit 1
fi
printf 'Built %s\n' "$app"
