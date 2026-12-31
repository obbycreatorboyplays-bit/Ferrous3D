#!/bin/bash
# Build Rust Blender for iOS on Linux and package an (ad-hoc signed) IPA.
# Requires: rustup target aarch64-apple-ios, clang-19 + lld-19, theos iPhoneOS16.5.sdk, ldid (optional).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source /workspace/tools/ios/env-ios.sh
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/workspace/tools/target-rb}
cd "$ROOT"
if [ "${SKIP_BUILD:-0}" != "1" ]; then
  cargo build --release --target aarch64-apple-ios -p rust-blender --bin rust-blender
fi
BIN="$CARGO_TARGET_DIR/aarch64-apple-ios/release/rust-blender"
OUT="$ROOT/dist"
APP="$OUT/Payload/RustBlender.app"
rm -rf "$OUT/Payload" && mkdir -p "$APP"
cp "$BIN" "$APP/RustBlender"
llvm-strip-19 -x "$APP/RustBlender" 2>/dev/null || true
cp "$ROOT/ios/Info.plist" "$APP/Info.plist"
cp "$ROOT"/ios/icons/AppIcon*.png "$APP/"
printf 'APPL????' > "$APP/PkgInfo"
python3 -c "import plistlib,sys; plistlib.load(open('$APP/Info.plist','rb')); print('Info.plist OK')"
if [ -x /workspace/tools/ldid ] && [ "${NO_SIGN:-0}" != "1" ]; then
  /workspace/tools/ldid -S"$ROOT/ios/entitlements.plist" "$APP/RustBlender" && echo "ad-hoc signed with ldid"
fi
cd "$OUT" && rm -f RustBlender.ipa && zip -qr -X RustBlender.ipa Payload
ls -la "$OUT/RustBlender.ipa"
file "$APP/RustBlender"
