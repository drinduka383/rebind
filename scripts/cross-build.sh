#!/usr/bin/env bash
set -euo pipefail

# Cross-compile static zero-dependency Rebind binaries for Raspberry Pi and Linux e-readers.
# Requires: rustup + cargo-zigbuild + zig (https://github.com/rust-cross/cargo-zigbuild)

OUT_DIR="${1:-dist}"
mkdir -p "$OUT_DIR"

TARGETS=(
  "aarch64-unknown-linux-musl"      # Raspberry Pi 4/5 (64-bit)
  "armv7-unknown-linux-musleabihf"  # Raspberry Pi (32-bit), Kobo, modern Kindle, PocketBook
)

for target in "${TARGETS[@]}"; do
  echo "==> Building rebind for ${target}..."
  rustup target add "$target"
  cargo zigbuild --release -p rebind-cli --target "$target"
  cp "target/${target}/release/rebind" "${OUT_DIR}/rebind-${target}"
done

# Bundle KOReader plugin zip with ARMv7 binary included
KO_STAGE="${OUT_DIR}/koreader-stage/rebind.koplugin"
rm -rf "${OUT_DIR}/koreader-stage"
mkdir -p "${KO_STAGE}/bin"
cp koreader/rebind.koplugin/_meta.lua "${KO_STAGE}/"
cp koreader/rebind.koplugin/fsm.lua "${KO_STAGE}/"
cp koreader/rebind.koplugin/main.lua "${KO_STAGE}/"
cp "${OUT_DIR}/rebind-armv7-unknown-linux-musleabihf" "${KO_STAGE}/bin/rebind"
chmod +x "${KO_STAGE}/bin/rebind"

echo "==> Artifacts written to ${OUT_DIR}/"
ls -lh "${OUT_DIR}"
