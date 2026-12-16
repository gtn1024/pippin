#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RAW_DIR="$ROOT/ohos/entry/src/main/resources/rawfile"
TEST_DIR="$ROOT/third_party/test-streams"

mkdir -p "$RAW_DIR" "$TEST_DIR"

encode_444() {
  local out="$1"
  local w="$2"
  local h="$3"
  local frames="$4"
  local crf="$5"
  local dur
  dur="$(awk "BEGIN { printf \"%.4f\", $frames / 30.0 }")"
  ffmpeg -y -hide_banner -loglevel error \
    -f lavfi -i "testsrc2=size=${w}x${h}:rate=30:duration=${dur}" \
    -vf "scale=in_range=full:out_range=full:out_color_matrix=bt709,format=yuv444p" \
    -c:v libx265 -preset faster \
    -x265-params "wpp=1:keyint=30:bframes=0:crf=${crf}:range=full:colorprim=bt709:transfer=bt709:colormatrix=bt709" \
    -color_range pc -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
    -f hevc "$out"
}

echo "Generating HEVC 4:4:4 test streams..."
encode_444 "$TEST_DIR/t444.hevc" 1280 720 30 22
ffmpeg -y -hide_banner -loglevel error \
  -f lavfi -i "testsrc2=size=1280x720:rate=30:duration=1.0" \
  -vf "format=yuv420p" \
  -c:v libx265 -preset faster \
  -x265-params "wpp=1:keyint=30:bframes=0:crf=22" \
  -f hevc "$TEST_DIR/t420.hevc"

encode_444 "$RAW_DIR/demo_444_720p.hevc" 1280 720 60 22
encode_444 "$RAW_DIR/demo_444_1440p.hevc" 2560 1440 60 24

for f in "$TEST_DIR/t444.hevc" "$TEST_DIR/t420.hevc" "$RAW_DIR/demo_444_720p.hevc" "$RAW_DIR/demo_444_1440p.hevc"; do
  echo -n "$(basename "$f"): "
  ls -lh "$f" | awk '{printf "%s ", $5}'
  ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,profile,pix_fmt,width,height,color_range,color_space -of csv=p=0 "$f"
done
