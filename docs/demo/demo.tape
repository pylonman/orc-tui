# The demo GIF and screenshot in the README. Needs vhs (https://github.com/charmbracelet/vhs)
# and a release build. From the repo root:
#
#     cargo build --release
#     ORC_DATA=/path/to/ORC vhs docs/demo/demo.tape
#
# It runs with a throwaway copy of the sample settings, bookmarks and margin notes in this folder,
# so your own are never used or changed. The only chapter it opens is Part One of Anthem, which
# Project Gutenberg lists as in the public domain in the US (eBook #1250); the only other text from
# the CD it shows is a few short lines in the Find results. Margin notes need the window at least
# 116 columns wide at Medium text width: Width 1240 gives 119.
Output docs/demo.gif

Set Shell "bash"
Set FontFamily "MesloLGS Nerd Font Mono"
Set FontSize 16
Set Width 1240
Set Height 720
Set Padding 12
Set TypingSpeed 90ms
Set Framerate 24
Set PlaybackSpeed 1.0

Hide
Type `cfg=$(mktemp -d) && mkdir $cfg/orc-tui && cp docs/demo/bookmarks.toml docs/demo/marginalia.toml $cfg/orc-tui/`
Enter
Type `sed "s|@ORC_DATA@|$ORC_DATA|" docs/demo/settings.toml > $cfg/orc-tui/settings.toml`
Enter
Type `export XDG_CONFIG_HOME=$cfg PATH=$PWD/target/release:$PATH PS1='$ ' && clear`
Enter
Sleep 300ms
Type "orc-tui"
Enter
Sleep 1.5s
Show

# The library: open Anthem at Part One, with a margin note beside it.
Sleep 1.5s
Down
Sleep 500ms
Enter
Sleep 1s
Down
Sleep 500ms
Enter
Sleep 2.5s

# Turn the note's page, then write another note beside the next paragraph.
Type "+"
Sleep 2s
Type "+"
Sleep 800ms
Type "M"
Sleep 1.2s
Down
Sleep 800ms
Enter
Sleep 1s
Down
Sleep 1s
Type 'Alone is "a fearful word": to be alone is the great transgression.'
Sleep 800ms
Ctrl+S
Sleep 2.5s

# The book's notes, listed with m.
Type "m"
Sleep 2.5s
Escape
Sleep 800ms
Escape
Sleep 800ms
Escape
Sleep 800ms

# Bookmarks.
Type "b"
Sleep 1.2s
Right
Sleep 600ms
Down
Sleep 400ms
Down
Sleep 400ms
Right
Sleep 1.5s
Escape
Sleep 800ms

# Find "sense of life", whole word only.
Type "f"
Sleep 800ms
Type "sense of life"
Sleep 500ms
Alt+w
Sleep 1s
Enter
Sleep 2s
Screenshot docs/screenshot.png
Right
Sleep 800ms
Down
Sleep 400ms
Right
Sleep 2s
Escape
Sleep 600ms
Escape
Sleep 800ms

# Themes.
Type "t"
Sleep 800ms
Down@500ms 4
Sleep 1s
Escape
Sleep 600ms

# Help.
Type "h"
Sleep 1.5s
PageDown
Sleep 1.5s
Escape
Sleep 1.5s
Hide
Type "q"
Sleep 500ms
