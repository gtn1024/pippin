#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export OHOS_NDK_HOME="${OHOS_NDK_HOME:-/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native}"
export DEVECO_SDK_HOME="${DEVECO_SDK_HOME:-/Applications/DevEco-Studio.app/Contents/sdk}"
export NODE_HOME="${NODE_HOME:-/Applications/DevEco-Studio.app/Contents/tools/node}"

HVIGORW="/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw"
OHPM="/Applications/DevEco-Studio.app/Contents/tools/ohpm/bin/ohpm"

if ! rustup target list --installed | grep -q '^aarch64-unknown-linux-ohos$'; then
  rustup target add aarch64-unknown-linux-ohos
fi

"$ROOT/scripts/build-ffmpeg-ohos.sh"

export PIPPIN_FFMPEG_DIR="$ROOT/third_party/ffmpeg-ohos-arm64"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$OHOS_NDK_HOME/llvm/bin/clang"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_RUSTFLAGS="-C link-arg=--target=aarch64-linux-ohos -C link-arg=--sysroot=$OHOS_NDK_HOME/sysroot"

cargo build -p pippin-ohos --target aarch64-unknown-linux-ohos --release

mkdir -p "$ROOT/ohos/entry/libs/arm64-v8a"
cp "$ROOT/target/aarch64-unknown-linux-ohos/release/libpippin_ohos.so" \
   "$ROOT/ohos/entry/libs/arm64-v8a/libpippin_ohos.so"

cd "$ROOT/ohos"
if [ ! -d oh_modules ] && [ -x "$OHPM" ]; then
  PATH="$NODE_HOME/bin:$PATH" "$OHPM" install --all || true
fi
PATH="$NODE_HOME/bin:$PATH" "$HVIGORW" assembleHap --mode module -p product=default --no-daemon
