# Code review of v1.6.0

An outside review of the whole codebase at v1.6.0 (about 15k lines), received in sets. Each
finding was checked against the code before deciding. Fixes are batched into PRs once the
review is complete.

Decisions: **Fix**, **Skip** (true but not worth changing, with the reason), or **No change**
(the claim doesn't hold).

## Summary

| # | Finding | Decision |
|---|---|---|
| 1.1 | Unreadable bookmarks, notes or settings file is overwritten | Fix |
| 1.2a | UTF-8 BOM not stripped | Fix (cheap, comes with 1.1) |
| 1.2b | Control characters not escaped by `quote` | Skip |
| 1.2c | Single-quoted TOML strings not understood | Skip |
| 1.2d | Unclosed `pages = [` swallows the following lines | Skip |
| 1.2e | Temporary file left behind when a save fails | Fix |
| 1.3a | Windows AltGr triggers Ctrl shortcuts (quit, save, delete page) | Fix |
| 1.3b | A click on the "Window too small" note can open a list row | Fix (same as 4.4) |
| 1.3c | Help scroll `usize::MAX` becomes -1 in `move_by` | Fix (one line; see 4.5) |
| 1.3d | Empty bookmarks list says "Press b" to add one | Fix |
| 1.3e | Copy thread left running when the copy screen's terminal fails | Fix (with 2.6b) |
| 1.3f | Esc just before the rename doesn't cancel a copy | Fix (one line) |
| 1.3g | Two copies at once share `.part` names | Skip |
| 1.3h | Cancelling a copy of a just-mounted CD opens the CD anyway | Fix (one line) |
| 1.3i | Saved folder that turns up but won't open fails silently | Fix (one line) |
| 1.3j | Discovered CD path passed through `to_string_lossy` | Skip |
| 1.3k | Locate screen's Ctrl+C ignores Caps Lock | Fix (one character) |
| 1.4a | Search highlight across a page marker inside a word | No change |
| 1.4b | Space-only lines escape blank-line trimming | No change |
| 1.4c | Phrases across no-break spaces can't be found | Skip |
| 2.1 | `.GRP` name check can panic on a non-ASCII name | Fix (one line) |
| 2.2 | Out-of-order records can panic in reduced memory mode | Fix (one line) |
| 2.3 | Unchecked text length corrupts link offsets | Fix (one line) |
| 2.4 | CNT.IDX read error shows an empty library | Fix |
| 2.5 | Metadata read allocates before checking the format | Skip |
| 2.6a | Signal thread restores the terminal while the main thread draws | Skip |
| 2.6b | Closing the app during a CD copy leaves the `.part` files | Fix |
| 2.7a | Switching to reduced memory doesn't check block checksums | No change |
| 2.7b | Reduced memory mode keeps one OBJ.aaa handle for the session | Skip |
| 3.1 | `cut_end` and `wrap_plain` count characters, not columns | Fix |
| 3.2 | Rows padded by character count (options, notes list and other lists) | Fix |
| 3.3 | `draw_title_bar` mixes the two measures | Fix (consistency) |
| 3.4 | `fit_hints` and `hint_keys` count characters | Skip |
| 4.1 | `Browser` holds too much; popup state split; four exit flags | Skip the split; Fix: one `exit` field |
| 4.2 | `render` changes state and reads from disk | Skip |
| 4.3a | Tree popups repeat sizing, rows and scrolling | Skip |
| 4.3b | Bookmarks and notes files repeat `Place` fields and load/save | Fix (with 1.1) |
| 4.3c | Block-reading loop written twice in `title.rs` | Skip |
| 4.3d | `Error(pub String)` is string-typed | Skip |
| 4.4 | A click on the "Window too small" note can open a list row | Fix |
| 4.5 | Help scroll set to `usize::MAX` | Fix (one line, from 1.3c) |
| 5.1 | Help builds its lines 5 times a frame | Skip |
| 5.2 | Tree popups rebuild their order and rows on every key and frame | Skip |
| 5.3 | `note_boxes` rewraps every note several times a frame | Skip |
| 5.4 | `Title::links` as a `BTreeMap` | Skip |
| 5.5 | Key repeats (`KeyEventKind::Repeat`) are ignored | No change |
| 6.1a | No CI tests for LZ77, phrase expansion, record decoding, CNT.IDX | Fix (tests from hand-built bytes) |
| 6.1b | No CI tests for the container, B-trees, links, reduced memory | Skip (covered by the real-data tests) |
| 6.2 | Missing edge-case tests | Fix, as part of each fix |

## 1. Bugs and data safety

### 1.1 Unreadable bookmarks, notes or settings file is overwritten: Fix

`bookmarks::load` (`src/bookmarks.rs:98`), `marginalia::load` (`src/marginalia.rs:168`) and
`Settings::load` (`src/settings.rs:195`) treat any read error as an empty file. The next save
then replaces the whole file with only what is in memory. `update_at` (`src/settings.rs:104`)
already guards against this; these three loads don't.

Confirmed. Ways it can happen:

- Editing `marginalia.toml` in an editor that saves in a non-UTF-8 encoding: one accented
  character makes `read_to_string` fail, the app opens with no notes, and saving the next note
  deletes all the others.
- On Windows, antivirus or OneDrive briefly locking the file as the app starts.

Margin notes are the user's own writing, so this is the one finding that can lose real work. The
marginalia plan asked for file handling "as simple as bookmarks, not overly defensive"; this is
not an edge-case guard but protection against losing every note, so it fits that.

Fix, the same for all three files, in one shared read function:

- A missing file still means empty.
- Any other error: leave the file alone, say so at startup (for example "marginalia.toml couldn't
  be read: …; notes won't be saved until it's fixed"), and refuse to save to that file this
  session.

Details to get right (from the reply to this section):

- **The startup message wins.** `Browser::new` (`src/tui.rs:228-231`) sets "Press l to return
  to …" as the startup status; a file that couldn't be read must take priority over it.
- **Saving a note returns an error.** `marginalia::save` must fail rather than skip the write
  quietly. `save_note` (`src/tui/note_entry.rs:247`) already keeps the entry box open with the
  draft and puts the error in the footer when the save fails, so nothing more is needed there.
- **Settings use both paths.** `Settings::update` already refuses (`update_at`); `Settings::save`
  (used by Options, themes and the reading place) needs the same "couldn't be read at startup"
  guard, so the two agree.

### 1.2 Hand-rolled TOML parser and writer (`src/settings.rs:134-191`, `src/marginalia.rs:49-123`)

The app writes all three files itself and reads back exactly what it writes. These findings only
matter when someone edits a file by hand in ways the app never produces.

**a. UTF-8 BOM: Fix.** `.trim()` doesn't strip U+FEFF, so a file saved with a BOM spoils its
first line. Confirmed, but in files the app writes, line 1 is always the `# orc-tui …` comment,
so nothing is lost today. Stripping it is one line in the shared read function from 1.1.

**b. Control characters not escaped: Skip.** `quote` (`src/settings.rs:176`) escapes `"`, `\`,
`\n`, `\r` and `\t` but not U+0000-0008, U+000B-000C, U+000E-001F or U+007F, which strict TOML
forbids unescaped. Confirmed, but the app's own parser reads them back correctly; only other TOML
tools would object. None can get in: text boxes and the note editor receive only printable
characters (control keys arrive as key presses), and excerpts come from the CD's text.

**c. Single-quoted strings: Skip.** `without_comment`, `unquote` and `array_strings` only know
`"..."`, so a hand-written `'C:\#1\ORC'` is cut at `#`, and single-quoted pages in
`marginalia.toml` are dropped. Confirmed, but the app always writes `"..."`; this needs someone to
hand-write TOML literal strings.

**d. Unclosed `pages = [`: Skip.** If the `]` is missing, the following lines are read as part
of the array. Confirmed, but narrower than stated: a `[[note]]` line always ends it
(`src/marginalia.rs:95`), and the app writes `pages` last in each note, so only that note's
remaining lines are affected. A note is lost only if a hand edit both drops the `]` and moves
`pages` above `book`/`topic`.

**e. Temporary file left when a save fails: Fix.** `write_atomic` (`src/settings.rs:117`) leaves
`<file>.<pid>.tmp` behind if `write_all`, `sync_all` or `rename` fails (disk full, no
permission). Confirmed; harmless but untidy. Delete the temporary file on failure, about three
lines.

### 1.3 Input, mouse and popups

**a. Windows AltGr triggers Ctrl shortcuts: Fix.** Windows reports AltGr as Ctrl+Alt.
`types_char` (`src/tui/widgets.rs:213`) allows for that when typing, and the text boxes
(`TextInput::edit`, `NoteEditor::edit`) check it first. But several shortcuts check only for
Ctrl, without ruling out Alt:

- `on_key`'s Ctrl+C (`src/tui/input.rs:176`), which runs before the find prompt and the Data
  folder box get the key;
- the note entry's Ctrl+C, Ctrl+S and Ctrl+X (`src/tui/note_entry.rs:171-232`; Alt+M beside them
  does rule Ctrl out);
- the locate screen's Ctrl+C (`src/tui/locate.rs:364`) and the copy screen's
  (`src/tui/copy_screen.rs:133`).

Confirmed. On a Polish keyboard AltGr+C, S and X type ć, ś and ź, so typing ć in Find or a folder
quits the app, and typing ś in a margin note saves and closes it. The same mistake was fixed for
the text boxes in 0.9.4. Fix: these shortcuts require Ctrl without Alt, on every system (from the reply). That is
simpler than a `cfg!(windows)` branch, and matches Alt+M, which already rules Ctrl out. Elsewhere
it only means Ctrl+Alt+C, S or X no longer act as Ctrl+C, S or X, which no one presses on purpose.

**b. Clicks on the "Window too small" note: Fix.** The same finding as 4.4, found again here.
The review adds that keys still work while the window is too small. That is left as it is: a key
is deliberate, and q, Esc and Ctrl+C need to keep working; the click is the case that looks
harmless and isn't.

**c. Help scroll `usize::MAX` in `move_by`: Fix.** End or c sets Help's scroll to
`usize::MAX`, which drawing clamps. `move_by` (`src/tui/input.rs:94`) computes
`(*scroll as i64 + delta).max(0) as usize`, and `usize::MAX as i64` is -1, so a wheel or arrow
before the clamp sends the scroll to the top. As 4.5 explains, a draw always comes between, except
while the window is too small, where nothing is drawn. So it is barely reachable, but the cast is
wrong, and the fix is one line: `scroll.saturating_add_signed(delta as isize)`. This changes 4.5
from No change to Fix.

**d. Empty bookmarks list says "Press b": Fix.** `src/tui/bookmark_list.rs:237-238` still says
"Press b while reading to add one." In 1.6.0 B adds a bookmark while reading (the footer says
"B bookmark") and b lists them. Confirmed; a text change.

**e. Copy thread left running on a terminal error: Fix, with 2.6b.** The copy screen's loop
(`src/tui/copy_screen.rs:285-350`) returns with `?` if drawing or reading input fails, dropping
the thread's handle without cancelling it. The copy runs on, unseen, until the app ends, which
leaves the `.part` files. Confirmed. This is the same situation as 2.6b (the terminal has gone
during a copy), and the same mechanism fixes both: cancel the copy and delete its `.part`
files. Here, a guard that does that when the copy screen returns early.

**f. Esc just before the rename doesn't cancel: Fix.** `copy_file` checks the cancel flag between
chunks, but `copy_data` (`src/copy.rs:132-150`) doesn't check it again after `sync_all`. Flushing
up to 459 MB can take seconds, and an Esc pressed then is ignored: the copy completes and opens.
Confirmed. Fix: check the flag before renaming.

**g. Two copies at once share `.part` names: Skip.** Two running copies of the app copying the
CD into the same folder at the same time would write the same `OBJ.aaa.part`. Confirmed, but
that needs two copies running at once, and the app is meant to be run once.

**h. Cancelling a copy of a just-mounted CD opens it anyway: Fix.** On Linux, when the saved folder
is the CD and it wasn't mounted, choosing "Copy the CD" mounts it (`src/tui/locate.rs:613-629`).
If the copy is then cancelled, the next check (every 2 s, `src/tui/locate.rs:574-586`) sees the
saved folder appear (`there && !was_there`) and opens the CD, though the user just cancelled.
Confirmed. Fix: after mounting a disc itself, the screen records whether the saved folder is now
there, so its own mount doesn't count as the folder turning up.

**i. A saved folder that turns up but won't open fails silently: Fix.** In that same check,
`if let Ok(data) = open_showing(..)` (`src/tui/locate.rs:577-582`) drops the `Err(msg)`, so
nothing says why it didn't open. It is tried only once (`was_there`), which is deliberate. Fix:
show the message, as `Action::Open` does.

**j. Discovered CD path through `to_string_lossy`: Skip.** `activate`
(`src/tui/locate.rs:387`) passes the CD's path on as a `String`. On Unix a mount point that isn't
valid UTF-8 would be mangled. But the CD's mount point comes from its label (OBJROM107, ASCII), and
the data folder is saved as text in `settings.toml` anyway, so a non-UTF-8 folder couldn't be
remembered either way.

**k. Locate screen's Ctrl+C ignores Caps Lock: Fix.** `src/tui/locate.rs:364` checks only
`'c'`, where `on_key` and the copy screen accept `'c' | 'C'` (some terminals report Ctrl+C with
Caps Lock on as Ctrl+Shift+C). Confirmed; one character, done together with 1.3a.

### 1.4 Layout and search

**a. Search highlight across a page marker inside a word: No change.** With page markers shown,
a marker splitting a word (`foo<an_1>bar`) makes the highlight cover the marker
(`src/layout.rs:468-486`). This was found and decided in October 2026: a fix (PR #6) was closed
unmerged because the CD has no such markers: 7,747 stand alone, 91 start a word and 40 end one,
none sit inside a word.

**b. Space-only lines escape blank-line trimming: No change.** A paragraph that is indented,
centred or right-aligned and starts with a line break would leave a line of only spaces
(`src/layout.rs:440-445`, `518-539`), which `is_blank` (empty runs) doesn't count as blank, so
it wouldn't be trimmed at a chapter's start or end. The code path is real, but it never happens on
the CD: laying out all 711 chapters at widths 60 and 100, with page markers shown and hidden,
produced no space-only lines at all.

**c. Phrases across no-break spaces can't be found: Skip.** `fill` (`src/search.rs:88-90`) maps
each U+00A0 to a space without merging it with neighbouring spaces, while `needle`
(`src/search.rs:198`) collapses whitespace. So a phrase whose words are separated by more than
one space-like character can't be matched. Confirmed, and checked on the CD: all 1,941 no-break
spaces are in runs next to other spaces, in 18 chapters, 15 of them Contents pages, where they
space out a chapter number, its title and its page number ("VIII ␣␣␣The John Galt Line ␣␣␣204").
Words in titles and text are still found; only a phrase reaching across that spacing, such as
"VIII The John Galt Line", isn't. Fixing it means search and layout agreeing on where words
break, a change for nothing anyone would search for.

## 2. Damaged data and system details

The CD's data never changes, but the app already promises a damaged or truncated OBJ.aaa gives an
error rather than a crash (`Blocks` in `src/orc/title.rs`, the B-tree loop guard in
`src/orc/container.rs`). Where a gap breaks that promise and the fix is a line, it is fixed;
nothing here affects the real CD, whose data loads cleanly.

### 2.1 `.GRP` name check can panic: Fix

`load_groups` (`src/orc/title.rs:643`) checks `n[n.len() - 4..]` on directory names, which
`read_btree` decodes with `from_utf8_lossy` (`src/orc/container.rs:80`). A damaged name ending in
a multi-byte character puts `len - 4` mid-character and panics. Confirmed; the CD's names are all
ASCII. Compare `n.as_bytes()` instead: the same check, written so it can't panic.

### 2.2 Out-of-order records in reduced memory mode: Fix

`load_topics` (`src/orc/title.rs:561-609`) makes each record's position in the file move forward,
but not its position in the decompressed stream: `Blocks::position` (`src/orc/title.rs:342`)
doesn't check that the offset lies inside its block's text. With a damaged offset, a later record
can start before an earlier one. In reduced memory mode `Title::chunk` reads from the first
record's start, so `Chunk::get` (`src/orc/title.rs:167`) then subtracts below zero and panics.
Confirmed (damaged data only; normal mode slices the whole stream and is unaffected). Fix: reject
a record that starts before the previous one as "corrupt topic record".

### 2.3 Unchecked text length: Fix

`text_len` comes from the record (`src/orc/title.rs:569`) and is added to `text_count`, which
only a `debug_assert!` (`src/orc/title.rs:597`) keeps within its 15 bits. Confirmed: on damaged
data a debug build panics, and a release build quietly writes wrong link offsets, so links land in
the wrong place. Memory is not at risk: `unphrase` already caps what it allocates. The CD's
largest count is 15,054 of 32,767. Fix: turn the `debug_assert!` into a "corrupt topic record"
error, so both builds behave the same.

The reply suggested also checking `text_len > 0x7FFF`, or `checked_add`, so `text_count` can't
overflow. Not needed: the check runs on every record as its offset is stored, `text_count` is
reset at each block, and `text_len` is a non-negative `i32`. At most it reaches 0x7FFF plus one
`text_len`, under 2^31, far from overflowing `usize`. Checking at the point of use, where the
value has to fit in 15 bits, is the check that matters.

### 2.4 CNT.IDX read error shows an empty library: Fix

`load_library` (`src/orc/contents.rs:76`) uses `fs::read(..).unwrap_or_default()`, so if
CNT.IDX can't be read (a CD read error, permissions) the library is simply empty, with no
explanation. Confirmed. Fix: return the error and show it in the footer ("Couldn't read CNT.IDX:
…"), as other read failures are.

### 2.5 Metadata read allocates before checking the format: Skip

`read_at` (`src/orc/container.rs:219-227`) allocates the length an internal file's header gives
before checking that the file's contents are valid. Confirmed, but it already refuses any length
past the end of OBJ.aaa, so the most it can allocate is the file's own size (26 MB copied, 459 MB
on the CD), briefly, before the format check fails with an error. Only a damaged header gets
there.

### 2.6 Unix shutdown thread (`src/tui/shutdown.rs:38-48`)

**a. Terminal restored while a frame is drawn: Skip.** When a signal arrives, the shutdown thread
restores the terminal and exits while the main thread may be writing a frame. Confirmed, but a
frame takes about 0.2 ms and is only drawn after input, so the two rarely overlap. For SIGHUP the
terminal is already gone, and the worst case otherwise is a few stray characters after the app
ends.

**b. `.part` files left behind: Fix.** `std::process::exit` doesn't run destructors, so closing
the terminal window or the console during a CD copy skips `Partial`'s cleanup
(`src/copy.rs:99`). It leaves `OBJ.aaa.part` in the data folder: up to 26 MB for "Just the
data", up to 459 MB for "Everything". Nothing removes it unless another copy is made. Confirmed,
and the copy code means to leave nothing behind. Fix: the shutdown handler (Unix and Windows)
deletes the `.part` files of a copy in progress.

Implementation notes (from the reply to this section):

- The reply said `remove_file` fails on Windows while the copy thread still has the file open,
  so the handler would have to cancel and wait. That doesn't apply here: Rust's `std` opens
  files with `FILE_SHARE_DELETE` (`OpenOptions`' default share mode), so the delete succeeds
  while the file is open, and Windows removes it when the handle closes as the process ends. No
  waiting is needed.
- The handler should still set the copy's cancel flag before deleting, so the copy thread stops
  writing instead of carrying on to its size check and rename.

## 3. Unicode display width

Several shared helpers measure text with `.chars().count()`, where screen columns
(`unicode-width`, already a dependency and used by `TextInput` and `NoteEditor`) are what
matters.

Where wide characters can come from decides which of these matter. The CD's text is Windows-1252,
whose characters are all one column, so chapter names, book names, excerpts and the title bar are
the same either way. Text the user brings is not:

- margin notes (CJK text and many emoji are two columns wide);
- folder paths, such as a Windows user folder with a Japanese name;
- error messages from the system, which Windows gives in the user's language.

Rows are drawn as `Paragraph`s clipped to their area, so a too-wide row doesn't spill past a
popup's border as the review says; its right end is cut off instead: the `›` in Options, or the
line number in the notes list.

### 3.1 `cut_end` and `wrap_plain` count characters: Fix

`cut_end` (`src/tui/widgets.rs:152-161`) and `wrap_plain` (`src/tui/widgets.rs:399-424`).
Confirmed. `cut_end` shortens margin-note lines in the notes list and the data folder in
Options. `wrap_plain` wraps paths and error messages on the locate and copy screens and in
Help. Fix both to measure columns: `cut_end` keeps characters while they fit in `room - 1`
columns; `wrap_plain` measures words and hard-splits long ones by columns, never inside a wide
character. That covers most callers at once.

From the reply: when `wrap_plain` hard-splits a word by columns, each line must take at least one
character even if `width` is less than that character's width (a 2-column character in a
1-column width), as `note_editor::wrap_ranges` does, or the loop never ends.

### 3.2 Rows padded by character count: Fix

The padding that right-aligns a row's last part is computed from character counts next to the
`cut_end` calls:

- Options `spread` (`src/tui/options.rs:135-138`), named in the review: the data folder row.
- The notes list (`src/tui/note_list.rs:170-176`), not named in the review, and the case most
  likely to be seen: each row is the start of a note's first line, then its line number.
- The bookmarks list (`src/tui/bookmark_list.rs:268-277`), the library tree
  (`src/tui/tree.rs:185-187`) and find results (`src/tui/find.rs:539-540`): only CD text
  today, changed so every row is measured the same way.

### 3.3 `draw_title_bar` mixes the two measures: Fix (consistency)

`draw_title_bar` (`src/tui/widgets.rs:90-114`) uses `.width()` for the right part and
character counts for the title and left part. Confirmed; only CD names and the app's own text reach
it, so nothing is misplaced today. It calls `cut_end`, so it changes with 3.1 anyway: use
`.width()` throughout.

### 3.4 `fit_hints` and `hint_keys` count characters: Skip

`fit_hints` (`src/tui/widgets.rs:165`) and `hint_keys` (`src/tui/mouse.rs:116-169`) only
see the app's own key hints (ASCII, arrows, `·`), which are one column per character, so
characters and columns are the same. `hint_keys` works out which column a click lands on by
position within those strings. Switching measure changes nothing it can be given.

## 4. Architecture and maintainability

### 4.1 `Browser` holds too much: Skip the split; Fix the exit flags

`Browser` (`src/tui.rs:113-179`) has about 35 fields: data, preferences, view state, popup
state, last-drawn geometry, and exit flags (`reload`, `copy_cd`, `data_lost`, `read_error`,
plus `on_key`'s `bool` for quitting). The review suggests an `Action` enum returned from
`on_key`/`on_mouse` and keeping popup state in the `Overlay` variants.

The field count is accurate, but splitting `Browser` was already considered and declined in the
2026-11-21 review. It was split earlier into `Prefs`, `Reader`, `Library` and `Book`.

Popup state already follows a stated rule (`Overlay`'s doc comment, `src/tui.rs:59-63`): a
popup's state lives in its variant unless it outlasts the popup. The cases the review calls
inconsistent are those exceptions: the bookmark and note trees (reset when opened, but drawing them
needs the rest of `Browser`), the find prompt (remembers the last search) and the search
results (kept for n/N).

The exit flags are set deep inside nested handlers (Options › Data folder, the copy prompt), so
returning an `Action` would mean passing it back through every handler. They are read in one
place, `run_browser`. Since fixes are batched anyway: one `exit: Option<Exit>` field replaces `reload`, `copy_cd` and
`data_lost`, so only one exit can be pending and `run_browser` reads one `match`. Agreed in the
reply, which applied the test "split only where it removes borrow friction or makes state
changes clearer". The rest was measured too:

- **No performance gain.** A frame takes about 0.17 ms and is drawn only after input. The one
  cost the struct's shape causes is a `Theme` clone per frame (`src/tui.rs:254`), microseconds.
- **Little maintainability gain.** The borrow friction is three spots: `Clicks`' `RefCell`
  (`src/tui/mouse.rs:51`), and the bookmark and note lists copying their rows before drawing
  (`bookmark_list.rs:220`, `note_list.rs:118`), all because drawing needs `&mut self` for its
  caches. Removing them means a draw-cache struct and a new signature for nearly every
  `render_*` function across about 14 files.
- Behaviour is already split by feature: 15 `impl Browser` blocks in 15 files.

### 4.2 `render` changes state and reads from disk: Skip

`render` (`src/tui.rs:249`) records the window size and body position, lays the chapter out
again when the width changes (`relayout`), opens `DataLost`, and `place_line_number`
(`src/tui/bookmark_list.rs:195-216`) reads chapters to number bookmark and note lines.
`run_browser` (`src/tui.rs:586-589`) draws again when a read failed.

Accurate, but the layout depends on the window's size, which is known when drawing, and the
layouts are cached. Disk reads happen only in reduced memory mode (otherwise the text is in
memory). The second draw is a 4-line retry for a failed read. Moving layout out of `render` would
mean working out every screen's geometry before drawing it, a large change with nothing to show
for it.

The review says two bugs come from this. One is real but has a simpler cause (4.4); the other
isn't a bug (4.5).

### 4.3 Duplication

**a. Tree popups: Skip.** `bookmark_list.rs`, `note_list.rs` and `find.rs`'s
`render_results` each size their popup (one line, with different limits: 40-80, 40-80, 50-90
columns) and keep the selection on screen (three lines). The tree itself, its rows and keys
are already shared in `src/tui/tree.rs`. What's left differs per list, and sharing it would add
parameters rather than remove code.

**b. Bookmarks and notes files: Fix, with 1.1.** `bookmarks.rs` and `marginalia.rs` each parse
and write a `Place` (`book`, `topic`, `paragraph`, `word`) and each have their own
`path`/`load`/`save`. 1.1 adds a shared function to read these files anyway, and they will
share the `Place` fields there too.

**c. Block-reading loop in `title.rs`: Skip.** `Blocks::read_block`
(`src/orc/title.rs:318-339`) and `Title::read_blocks` (`src/orc/title.rs:833-858`) both read
blocks `READ_GROUP` at a time, but they do different jobs: the first decompresses the stream once
at load, keeping its read buffer between calls and recording checksums; the second rereads blocks
in reduced memory mode and checks them against those checksums. The shared part is about five
lines.

**d. `Error(pub String)`: Skip.** (`src/orc/container.rs:17-18`) The errors are only shown to
the user. Nothing matches on them, so an error enum would add a type and a `Display` for each
case without changing behaviour.

### 4.4 A click on the "Window too small" note can open a list row: Fix

Named in passing in 4.2; confirmed. When the window is smaller than 75×24, `render` clears the
click targets and returns before updating `body_top` and `body_height`
(`src/tui.rs:257-262`), which is meant to make clicks do nothing. But a click with no target in
the library or chapter list goes to `click_list` (`src/tui/mouse.rs:290`), which uses the
`body_top`/`body_height` of the last full-size frame. Clicking the note selects the row that
was there, and a second click opens it, unseen. Fix: `click_list` does nothing while the window
is too small.

### 4.5 Help scroll set to `usize::MAX`: Fix (one line)

End or c in Help sets `scroll` to `usize::MAX` (`src/tui/help.rs:312, 319`), meaning "the
bottom". The review counts this as a bug that depends on `render`. It doesn't show: drawing
clamps `scroll` and stores it back (`src/tui/help.rs:259`), and `run_browser` draws after
every event, so the next key always sees the clamped value (End then ↑ moves up a line). While the
window is too small nothing is drawn, so nothing is visible either, and the next full draw clamps
it.

Changed by 1.3c, which names the line: `move_by` casts the scroll to `i64`, and `usize::MAX`
becomes -1. It's reachable only while the window is too small, but the cast is wrong and the fix
is one line.

## 5. Performance

The review itself calls these "low-effort wins", none urgent. Frames are drawn only after input
(a key, a click, a resize), not on a timer, so per-frame work runs a few times a second at most
while keys are held. A reader frame measured 0.17 ms (2026-12-06), and a similar list of small
costs was measured then and found not to matter. Each item below is true; none is worth a change.

### 5.1 Help builds its lines 5 times a frame: Skip

`render_help` (`src/tui/help.rs:214-255`) calls `help_lines` for the page shown and for all four
pages to size the window, and each call rescans `HELP_PAGES` for the key column's width. That is a
few hundred short lines, built only while Help is open: microseconds.

### 5.2 Tree popups rebuild on every key and frame: Skip

The bookmarks, notes and results lists rebuild the library order (a `HashMap` of the CD's 22 books),
sort, and rebuild their rows (`src/tui/bookmark_list.rs:22-45`, `src/tui/input.rs:85-108`). The
lists hold a handful to a few hundred entries (the search caps its results), so this is microseconds
per key.

### 5.3 `note_boxes` rewraps notes several times a frame: Skip

`note_boxes` (`src/tui/notes.rs:134-157`) sorts the chapter's notes and wraps each page, about
twice a frame while reading and four times with the note picker open. A page is at most 8 lines of
28 columns, and a chapter holds a few notes, so it is microseconds. Worth caching only if a chapter
ever holds hundreds of notes.

### 5.4 `Title::links` as a `BTreeMap`: Skip

`links` (`src/orc/title.rs:142`) holds |CONTEXT's 7,629 entries (the review says about 9,920;
that is the number of links, many of which share a target). Building it was measured at 0.22 ms
(2026-12-07), at startup, and it is looked up once per link followed. A sorted `Vec` with
`binary_search_by_key` would save a little memory and nothing anyone could notice.

### 5.5 Key repeats are ignored: No change

The event loops accept only `KeyEventKind::Press` (`src/tui.rs:594`, `src/tui/locate.rs:596`,
`src/tui/copy_screen.rs:322`). crossterm 0.29 reports `Repeat` only when the app turns on the
kitty keyboard protocol's event types (`PushKeyboardEnhancementFlags`), which ORC-TUI never does.
Otherwise a held key arrives as repeated `Press` events on Unix, and on Windows too. So holding
↓ scrolls as expected everywhere today. If the app ever turns those flags on, it should accept
`Repeat` then.

## 6. Test coverage

### 6.1 Decoder tests that CI can run

The review says almost all `src/orc` tests are `#[ignore]` (they need the CD's data, which can't
be put in the repo or CI). That overstates it: of 19 tests in `src/orc`, 7 are ignored, and CI
runs the other 12 (Windows-1252, finding the data and CDs, positional reads, the optional hyphen,
damaged block positions). But the core of the decoder is true to the claim: it is only tested
against the real CD, so CI never checks it. The ignored tests are thorough when run: every
chapter decodes to a fixed checksum, all 9,920 links resolve, and reduced memory mode reads the
same text.

**a. LZ77, phrase expansion, record decoding and CNT.IDX: Fix.** These take bytes and return
bytes or paragraphs, so tests can build their input by hand:

- `lz77` / `lz77_into` (`src/orc/title.rs:197-230`): literals, back-references, and a corrupt
  stream staying within the 9x cap;
- `unphrase` (`src/orc/title.rs:661`): phrase references with and without the trailing space, a
  phrase longer than `PHRASE_COPY`, a short `expanded_len`;
- `record::decode` (`src/orc/record.rs:17`): plain text, a paragraph break, a font change, a link
  start and end;
- `load_library` / `books` (`src/orc/contents.rs`): CNT.IDX is a text file, so a small one is
  easy to write, and 2.4 changes `load_library` anyway.

**b. The container, B-trees, links and reduced memory: Skip.** `DataFile::open`, `read_btree`,
`end_without`, `Title::link_target` and `set_reduced` need a whole OBJ.aaa: a test fixture
would mean writing an encoder for the format, as much code as the decoder, kept only for tests.
The ignored tests cover these against the real file, and running them
(`ORC_DATA=<folder> cargo test --release -- --ignored`) stays part of any change to `src/orc`.

### 6.2 Missing edge-case tests: Fix, as part of each fix

The cases the review lists come with the fixes in this review, each with its test:

- unreadable, non-UTF-8 and BOM-prefixed settings, bookmarks and notes files (1.1, 1.2a);
- a copy cancelled part-way through, or just before the rename, leaving no `.part` files (1.3f,
  2.6b). The existing `a_cancelled_copy_leaves_nothing` (`src/copy.rs:212`) cancels before the
  copy starts, so it doesn't cover these;
- display width with wide characters (3.1-3.3).

Behaviour this review decided to leave alone (no-break spaces in search, 1.4c; single-quoted or
unclosed TOML, 1.2c-d) gets no test.

## 7. What the review found done well

No action; kept so the record is complete. The review singled out:

- `Title`'s concurrency and memory model: `RwLock<Content>` with `Arc<Vec<u8>>` for lock-free
  decoding in normal mode, positional reads in reduced memory mode, the compile-time check that a
  `Record` is 16 bytes (`src/orc/title.rs:92`), and the measured allocator tuning with its
  `mi_version()` guard.
- The search: per-thread buffers reused, positions worked out only for matches, chapters handed out
  in order across scoped threads, and `COLLECT = MAX_HITS + 1` to tell when results were cut.
- The reader and mouse: positions kept as text anchors so resizing doesn't drift, binary searches
  that keep 11,000-line chapters fast, clicks that act on release and not when dragged off, and
  the terminal restored after a panic or a closed window.
- Themes: stripe contrast raised automatically for 256-colour terminals, with contrast tests across
  the themes.
