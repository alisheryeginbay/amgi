#!/usr/bin/env bash
# Build the Rust core for iOS and package it for an iOS app to link.
#   scripts/build-core-ios.sh [debug|release]   (default: release)
#
# Writes target/ios/AmgiCore.xcframework, the static library for the iPhone and the
# simulator, for ios/ to link, and the Swift bindings to app/Sources, where
# scripts/build-core.sh writes them too: both come from the same core, so they match.
# Honors CARGO_TARGET_DIR.
set -euo pipefail

profile="${1:-release}"
if [[ "$profile" != "release" && "$profile" != "debug" ]]; then
    echo "usage: $0 [debug|release]" >&2
    exit 1
fi
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# Match the apps' minimum versions (app/Package.swift for the Mac).
export IPHONEOS_DEPLOYMENT_TARGET=26.0
export MACOSX_DEPLOYMENT_TARGET=26.0

ios_targets=(aarch64-apple-ios aarch64-apple-ios-sim)
installed="$(rustup target list --installed)"
for t in "${ios_targets[@]}"; do
    grep -qx "$t" <<<"$installed" || { echo "missing Rust target $t: rustup target add $t" >&2; exit 1; }
done

flags=(-p amgi-core)
[[ "$profile" == "release" ]] && flags+=(--release)

target="${CARGO_TARGET_DIR:-$root/target}"
out="$root/target/ios"

# The Mac build is the one the bindings are generated from, as in build-core.sh.
cargo build "${flags[@]}"
for t in "${ios_targets[@]}"; do
    cargo build "${flags[@]}" --target "$t"
done

bindings="$out/bindings"
rm -rf "$bindings"
cargo run -q -p uniffi-bindgen -- generate "$target/$profile/libamgi_core.dylib" --language swift --out-dir "$bindings"

# The app compiles the bindings through the `AmgiCore` and `amgi_coreFFI` targets of
# app/Package.swift, as the Mac app does, so they go to the same place, and the
# XCFramework holds only the libraries: headers in it would define `amgi_coreFFI` twice.
mkdir -p "$root/app/Sources/AmgiCore" "$root/app/Sources/amgi_coreFFI/include"
update() { cmp -s "$1" "$2/$(basename "$1")" || cp "$1" "$2/"; }
update "$bindings/amgi_core.swift" "$root/app/Sources/AmgiCore"
update "$bindings/amgi_coreFFI.h" "$root/app/Sources/amgi_coreFFI/include"

framework="$out/AmgiCore.xcframework"
rm -rf "$framework"
xcodebuild -create-xcframework \
    -library "$target/aarch64-apple-ios/$profile/libamgi_core.a" \
    -library "$target/aarch64-apple-ios-sim/$profile/libamgi_core.a" \
    -output "$framework" >/dev/null

echo "Core built for iOS ($profile): $framework; bindings written to app/Sources."
