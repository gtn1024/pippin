#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OHOS_NDK_HOME="${OHOS_NDK_HOME:-/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native}"
FFMPEG_VERSION="${FFMPEG_VERSION:-7.1.1}"

SRC_DIR="$ROOT/third_party/ffmpeg-src"
BUILD_DIR="$ROOT/third_party/ffmpeg-build-ohos-arm64"
PREFIX_DIR="$ROOT/third_party/ffmpeg-ohos-arm64"

if [ -f "$PREFIX_DIR/lib/libavcodec.a" ] && [ -f "$PREFIX_DIR/lib/libavutil.a" ]; then
  echo "FFmpeg already built in $PREFIX_DIR"
  exit 0
fi

LLVM_BIN="$OHOS_NDK_HOME/llvm/bin"
SYSROOT="$OHOS_NDK_HOME/sysroot"
if [ ! -x "$LLVM_BIN/clang" ] || [ ! -d "$SYSROOT" ]; then
  echo "OHOS NDK not found at $OHOS_NDK_HOME" >&2
  exit 1
fi

mkdir -p "$ROOT/third_party"
if [ ! -d "$SRC_DIR" ]; then
  TARBALL="$ROOT/third_party/ffmpeg-$FFMPEG_VERSION.tar.xz"
  if [ ! -f "$TARBALL" ]; then
    echo "Downloading FFmpeg $FFMPEG_VERSION..."
    curl -fsSL "https://ffmpeg.org/releases/ffmpeg-$FFMPEG_VERSION.tar.xz" -o "$TARBALL"
  fi
  mkdir -p "$SRC_DIR"
  tar -xf "$TARBALL" -C "$SRC_DIR" --strip-components=1
fi

rm -rf "$BUILD_DIR"
mkdir -p "$BUILD_DIR" "$PREFIX_DIR"

HOST_CC="$(command -v cc)"
TARGET_CFLAGS="--target=aarch64-linux-ohos --sysroot=$SYSROOT -fPIC -O3 -D__MUSL__"
TARGET_LDFLAGS="--target=aarch64-linux-ohos --sysroot=$SYSROOT"

cd "$BUILD_DIR"
"$SRC_DIR/configure" \
  --prefix="$PREFIX_DIR" \
  --enable-cross-compile \
  --arch=aarch64 \
  --target-os=linux \
  --cc="$LLVM_BIN/clang" \
  --cxx="$LLVM_BIN/clang++" \
  --ar="$LLVM_BIN/llvm-ar" \
  --ranlib="$LLVM_BIN/llvm-ranlib" \
  --strip="$LLVM_BIN/llvm-strip" \
  --nm="$LLVM_BIN/llvm-nm" \
  --host-cc="$HOST_CC" \
  --sysroot="$SYSROOT" \
  --extra-cflags="$TARGET_CFLAGS" \
  --extra-ldflags="$TARGET_LDFLAGS" \
  --enable-neon \
  --enable-asm \
  --enable-pic \
  --enable-static \
  --disable-shared \
  --disable-programs \
  --disable-doc \
  --disable-network \
  --disable-everything \
  --enable-decoder=hevc \
  --enable-parser=hevc \
  --disable-avdevice \
  --disable-avformat \
  --disable-avfilter \
  --disable-swscale \
  --disable-swresample \
  --disable-autodetect \
  --disable-zlib \
  --disable-bzlib \
  --disable-iconv \
  --disable-vulkan \
  --disable-vaapi \
  --disable-vdpau

make -j"$(sysctl -n hw.ncpu)"
make install
echo "Built FFmpeg for OHOS arm64 into $PREFIX_DIR"
