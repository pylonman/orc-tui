# ORC-TUI

An unofficial, third-party terminal reader for the data files of the **Objectivism Research
CD-ROM** (ORC). It opens only that CD's `OBJ.aaa` and `CNT.IDX`.

ORC-TUI is not affiliated with, endorsed by or supported by the publishers of the Objectivism
Research CD-ROM or the copyright holders of its content. It contains none of the CD's content and
does not replace the original product: it reads the data files (`OBJ.aaa` and `CNT.IDX`) from your
own copy of the CD.

![Finding "sense of life" across the library](https://raw.githubusercontent.com/pylonman/orc-tui/main/docs/screenshot.png)

## Features

- Browse the library by folder, book and chapter, and read with the text width, line spacing,
  visual ruler and page markers set the way you like. The library and chapter lists share the
  reader's text width and ruler, so every screen keeps the same layout.
- Find words or phrases in the whole library, in the books you tick, or in the chapter you're
  reading, with match case and whole word only. Step through the matches with `n` and `N`.
- Bookmark any place, and pick up where you left off, even after quitting (`l`).
- Write margin notes beside the text: short notes of one or more pages, kept beside the line they
  belong to. Turn them on in Options › Margin notes (Left or Right). `M` while reading writes a
  note, or picks one on screen to change or delete, and `m` lists them. Notes need a window wider
  than the text: 96, 116 or 136 columns at Narrow, Medium or Wide text width.
- Follow the page numbers in a book's index or contents to that page: `r`/`R` selects one and
  `Enter` (or a click) goes there. `Tab`/`Shift+Tab` go back and forward through the places you've
  been this session.
- Twelve colour themes, or your terminal's own colours.
- Reduced memory, for computers with very little to spare: Options › Reduced memory reads each
  chapter from `OBJ.aaa` as it's opened rather than keeping all the text in memory, saving about
  13 MB (on Linux the app then uses about 2 MB). It's off by default. With it on, `OBJ.aaa` stays open, so the
  drive or CD it's on must stay connected while you read.
- Mouse support: scroll with the wheel, click rows, checkboxes and text boxes, and click the keys
  shown in the footer or at the bottom of a window to press them. Right click goes back.
- Runs on Linux, macOS and Windows.

![ORC-TUI in use: reading Anthem with margin notes, the library, bookmarks, Find, themes and help](https://raw.githubusercontent.com/pylonman/orc-tui/main/docs/demo.gif)

The page shown is the opening of *Anthem*, Part One, which Project Gutenberg lists as in the public
domain in the US. The margin notes are examples.

## Running

Download the build for your system from [Releases](https://github.com/pylonman/orc-tui/releases), or build it yourself (below),
and run `orc-tui` in a terminal at least 75 columns wide and 24 rows high. There are no command-line options apart from `--help` and `--version`; everything
happens in the app.

ORC-TUI looks for the data files in the folder chosen last time, the current folder and the
program's folder, then where the CD's setup put the program and was run from: on Windows the
setup's install folder (`Program Files (x86)\Oliver Computing\The Objectivism Research CDROM`,
or wherever Windows recorded it), and on Linux and macOS the same in Wine and CrossOver. The setup
leaves the data on the CD, so these folders have it only if it was copied there.

When ORC-TUI finds the data this way, it says where and why the first time, and remembers the
folder.

If none of these has the data, ORC-TUI asks where to read it from: the CD, if it's in a drive (it
notices a CD put in while it asks), or a folder you enter. It remembers your choice.

It can also copy the CD to your computer, so the CD isn't needed afterwards: choose "Copy the CD to
this computer" there, or press Tab in Options › Data folder while reading from the CD. It copies
just the data (27 MB), leaving out 432 MB of filler at the end of `OBJ.aaa` that only pads out the
CD and that neither ORC-TUI nor the original viewer reads, or, if you choose, an exact copy (459 MB). The copy goes to `~/.local/share/orc-tui` on Linux, `~/Library/Application Support/orc-tui`
on macOS and `%LOCALAPPDATA%\orc-tui` on Windows, and is for your own use only: the CD's license
allows its use "for your own personal research and enjoyment".

Press `h` for a list of all the keyboard and mouse shortcuts, `o` for Options (themes, text width,
line spacing and more) and `i` for About. Arrow keys or WASD move, `z`/`x` page, `e`/`c` go to the
top or bottom, `f` finds, `b` lists bookmarks (`B` adds one while reading), `m` lists margin notes (`M` writes
or changes one while reading), `Tab`/`Shift+Tab` go
back and forward through the places you've been this session, `l` returns to where you left off (even after
quitting), `Esc` goes back. With the mouse, holding one button and clicking the other pages down
(hold left) or up (hold right).

On macOS the downloaded binary isn't signed by a registered developer, so Gatekeeper may block it.
Run `xattr -d com.apple.quarantine orc-tui` once to allow it.

## Building

Needs a recent stable Rust toolchain:

```sh
cargo build --release
```

The binary is `target/release/orc-tui`. `cargo test` runs the unit tests. Running
`ORC_DATA=/path/to/data cargo test --release -- --ignored` also runs the tests that need the real
data: one checks that the whole CD still decodes exactly as before, and one draws every screen.

`cross-build.sh` builds Windows and macOS binaries from Linux with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild); see the comments at its top.

`docs/demo/demo.tape` re-records the demo GIF and screenshot above with
[vhs](https://github.com/charmbracelet/vhs), using the sample settings, bookmarks and margin notes
beside it; see the comments at its top.

## License

ORC-TUI's source code is released under the [MIT License](LICENSE). The license covers this
program only, not the Objectivism Research CD-ROM or its data files.

The downloads also include `THIRD-PARTY-LICENSES.md`, the license notices of the open-source
components built into them (the Rust standard library and crates, and on Linux the musl C
library). It is written by [cargo-about](https://github.com/EmbarkStudios/cargo-about) from
`about.toml` and `about.hbs` when a release is built.
