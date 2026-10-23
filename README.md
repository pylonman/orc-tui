# ORC-TUI

An unofficial, third-party terminal reader for the data files of the **Objectivism Research
CD-ROM** (ORC). It opens only that CD's `OBJ.aaa` and `CNT.IDX`.

ORC-TUI is not affiliated with, endorsed by or supported by the publishers of the Objectivism
Research CD-ROM or the copyright holders of its content. It contains none of the CD's content and
does not replace the original product: it reads the data files (`OBJ.aaa` and `CNT.IDX`) from your
own copy of the CD.

## Running

Download the build for your system from [Releases](../../releases), or build it yourself (below),
and run `orc-tui` in a terminal. There are no command-line options apart from `--help`; everything
happens in the app.

ORC-TUI looks for the data files in the folder chosen last time, the current folder and the
program's folder. On Windows it also looks in the CD setup's install folder
(`Program Files (x86)\Oliver Computing\The Objectivism Research CDROM`, or wherever Windows
Installer recorded it). If none of these has the data, it asks for the folder and remembers it.

Press `h` for a list of all the keyboard and mouse shortcuts, `o` for Options (themes, text width,
line spacing and more) and `i` for About. Arrow keys or WASD move, `z`/`x` page, `f` finds, `b`
bookmarks, `Esc` goes back.

On macOS the downloaded binary isn't signed by a registered developer, so Gatekeeper may block it.
Run `xattr -d com.apple.quarantine orc-tui` once to allow it.

## Building

Needs a recent stable Rust toolchain:

```sh
cargo build --release
```

The binary is `target/release/orc-tui`. `cargo test` runs the unit tests. Running
`ORC_DATA=/path/to/data cargo test --release -- --ignored` also runs a test that draws every screen
against real data.

`cross-build.sh` builds Windows and macOS binaries from Linux with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild); see the comments at its top.

## Releases

Publishing a GitHub release whose tag is `v` plus the version in `Cargo.toml` (for example
`v0.9.0`) builds Linux, Windows and macOS binaries and attaches them to the release.

## License

ORC-TUI's source code is released under the [MIT License](LICENSE). The license covers this
program only, not the Objectivism Research CD-ROM or its data files.
