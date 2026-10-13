#!/bin/sh
# Builds test binaries for Windows and macOS into dist/, linking with Zig (cargo-zigbuild), so
# no Windows or Apple toolchain is needed.
#
# One-time setup:
#   rustup target add x86_64-pc-windows-gnu x86_64-apple-darwin aarch64-apple-darwin
#   zig on PATH (0.15.2 is installed in ~/.local/share/zig, linked from ~/.local/bin/zig)
#   cargo install --locked cargo-zigbuild
#
# The macOS build warns that xcrun can't find MacOSX.sdk; that's expected; Zig supplies the
# system library stubs. The result is a universal binary (Apple Silicon and Intel, macOS 13+).
set -eu
cd "$(dirname "$0")"
cargo zigbuild --release --target x86_64-pc-windows-gnu
cargo zigbuild --release --target universal2-apple-darwin
mkdir -p dist
cp target/x86_64-pc-windows-gnu/release/orc-tui.exe dist/orc-tui-windows-x86_64.exe
cp target/universal2-apple-darwin/release/orc-tui dist/orc-tui-macos-universal
ls -l dist
