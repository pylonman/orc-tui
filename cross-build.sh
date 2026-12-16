#!/bin/sh
# Builds test binaries for Windows and macOS into dist/, linking with Zig (cargo-zigbuild), so
# no Windows or Apple toolchain is needed.
#
# One-time setup:
#   rustup target add x86_64-pc-windows-gnu x86_64-apple-darwin aarch64-apple-darwin
#   zig 0.15 or later on PATH
#   cargo install --locked cargo-zigbuild
#
# The macOS build warns that xcrun can't find MacOSX.sdk; that's expected; Zig supplies the
# system library stubs. The result is a universal binary (Apple Silicon and Intel, macOS 13+).
set -eu
cd "$(dirname "$0")"
cargo zigbuild --release --target x86_64-pc-windows-gnu
echo
echo "Building for macOS. Two warnings that xcrun can't find MacOSX.sdk are expected: Zig supplies what's needed."
cargo zigbuild --release --target universal2-apple-darwin
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/orc-tui.exe dist/orc-tui-windows-x86_64.exe
cp target/universal2-apple-darwin/release/orc-tui dist/orc-tui-macos-universal
ls -l dist
