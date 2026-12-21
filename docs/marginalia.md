# Margin notes (marginalia): plan

Status: built. All six parts are in, the README, screenshot and GIF included. Last reviewed
2026-12-18.
Some of the behavior will need trying out; see [To settle by trying it](#to-settle-by-trying-it).

Margin notes are short notes you write beside the text while reading. They're kept in their own
file and drawn in the margin next to the place they belong to.

## Showing notes

- **Setting:** Off (the default), Left (notes on the left, text on the right) or Right. It's one
  setting for the whole app, saved in `settings.toml` and changed in the Options menu.
- **Off means off:** `m`, `M`, `+`, `-` and `=` do nothing, and the footer doesn't mention them.
- **Full text width never shows notes.** Notes need a fixed width beside the text.
- **Note width:** 28 columns whatever the text width, so a page of a note holds the same text at
  any size. With a 4-column gap between them, and the 2 columns the reader already keeps at each
  outer edge (where the ★ and the ruler go), notes need the text width plus 36 columns:

  | Text width   | Window width needed |
  | ------------ | ------------------- |
  | Narrow (60)  | 96                  |
  | Medium (80)  | 116                 |
  | Wide (100)   | 136                 |

  There's no height rule: the smallest window (75×24) already has 20 rows for the text.
- **Position:** the text and the notes are centered together as one block, so notes move the text
  16 columns to one side. The library and chapter list move with it, leaving the margin beside them
  empty, so the column is in the same place on every screen. The title in the title bar is centered
  on the column on every screen too.
- **When there's no room** (the window too narrow, or the text width at Full): notes are hidden, and
  come back when they fit again. The setting stays as it was; only changing it in the Options menu
  changes it. While notes are hidden:
  - Every screen is centered as if notes were Off.
  - `m` still opens the notes list. `M` opens nothing, and the footer says why: "Margin notes need a
    window 136 columns wide", or "Margin notes don't show at Full text width". `+`, `-` and `=` do
    nothing.
  - Choosing Left or Right in the Options menu is allowed, with the same message in the footer.
  - If the window gets too narrow while the picker is open, the picker closes (as it does when a
    resize moves every note off screen). If a note is being
    written, the entry box stays open, drawn over the edge of the text if it has to be, so a resize
    never loses what you typed.

  Whether notes show is worked out from the setting, the text width and the window width each time
  the screen is drawn. Resizing never writes to `settings.toml`.
- **Look:** notes are always single-spaced, whatever the line-spacing setting, in a dimmer color
  than the text.
- **Pages:** a note page is up to 8 lines, and a note can have several pages. A note with more than
  one shows which page it's on (`1/3`) on the row right under the page's text.

### Notes close together

- **Each note takes a full box:** 8 lines and the page-number row, 9 rows whatever its text, with
  at least one blank row before the next note. Most notes are more than a line or two, and this
  keeps the margin even and gives every note room to grow.
- A note starts beside its line. If the note above is in the way, it moves down until there's
  at least one blank row between their boxes. Notes are never combined.
- Having a lot to say about one place is what pages are for: add a page to the note that's there
  rather than another note beside it. Moving notes down is still needed, because two notes that are
  well apart at one text width or line spacing can be close together at another.
- Since every note takes the same room, turning pages or editing a note never moves the notes below
  it.
- The full box is only for spacing. Everything else goes by the rows a note's text takes: its
  longest page, plus the page-number row if it has more than one. A note counts as on screen while
  any of those rows are, even if its own line has scrolled off; that's what `+`/`-`, the picker and
  the notes list go by. Clicks land on a note only on those rows too, so the empty part of its box
  is just margin.
- Notes scroll with the text, partly off the screen at the top and bottom if need be. Their places
  are worked out once for the whole chapter, so they don't shift while scrolling.

## Where a note belongs and how it's stored

- **Anchor:** a note is pinned to a (book, topic, paragraph, word) position, the same way
  bookmarks are.
- **File:** `marginalia.toml`, next to `bookmarks.toml` in the config folder. It holds flat
  `[[note]]` records written in book, chapter and position order, with comment headings for
  books and chapters. Each record has:
  - `book`, `topic`, `paragraph`, `word`: the anchor
  - `excerpt`: a short piece of the text where the note is, for reading the file by hand
  - `pages`: a TOML array of strings, one per page, in order. Line breaks inside a page are
    escaped by `settings::quote`/`unquote`. Written one page to a line; an array on a single line is
    read too, as someone editing by hand might write it. A note with no text is skipped.
- **Notes whose book or chapter isn't in the data** are kept when the file is saved, as bookmarks are.
- **Reading and writing** work as they do for bookmarks: the file is read when the app starts, and
  each save writes the whole list with `settings::write_atomic`, so it's never left half written.
  There are no locks or backups. If the file has changed since the app last read or wrote it, as when
  the app is open in two windows, it's read again before a save and only the one change is made to
  it, so neither window loses the other's notes. A note changed in both is kept twice, as each window
  saved it, and one changed in the other window isn't deleted. Bookmarks work the same way.
- **A malformed note**, such as one with a mistyped number or a missing quote, is turned into a
  comment at the end of the file when the app starts, and the footer says so. The other notes load,
  saving works as usual, and later saves keep the comment. The file isn't meant to be edited by
  hand, so nobody should have to fix it to go on. Bookmarks work the same way.
- **If a save fails**, the footer says why and the entry box stays open with your text.
- **Find** doesn't search notes for now. A toggle could come later.

Example (made-up values):

```toml
# Atlas Shrugged

# Part One, Chapter I — The Theme
[[note]]
book = "ATLAS"
topic = 1234
paragraph = 12
word = 0
excerpt = "Who is John Galt?"
pages = [
  "First line of the note\nSecond line",
  "A second page",
]
```

## Keys

`m` and `M` work like `b` and `B` for bookmarks: the small letter lists, the capital writes.

| Key         | Where        | What it does |
| ----------- | ------------ | ------------ |
| `m`         | Every screen | Open the notes list (below). |
| `M`         | Reading      | With no notes on screen: write a new note. With notes on screen: open the note picker. |
| `+` `-` `=` | Reading      | Turn the pages of the top note on screen that has more than one: `+` or `=` next, `-` previous, going round at the ends. |

To delete a whole note, press `Del` on it in the note picker, or `Del`/`r` in the notes list, or
empty every page and save; each asks "Delete this note? y/n" first. To delete just one page,
press `Ctrl+X` on it in the entry box.

## Writing a new note

1. The text is dimmed and the note's line is highlighted, starting with the first line on screen
   where a new note fits. The empty entry box is in the margin beside it, moved up if it would run
   off the bottom.
2. `↑`/`↓` move the line (over blank lines and lines where a note doesn't fit, scrolling at the
   edges of the screen). Only the arrow
   keys do: `w` and `s` are typed, so a note can start with them.
3. Typing, or `Enter`, fixes the line. From then on `↑`/`↓` move the cursor in the box. This first
   `Enter` doesn't add a line to the note.

**Where a new note fits:** on a line with text, where its box, with a blank row above and below it,
doesn't overlap the box of a note already there. A new note can't be squeezed in between notes or
just under one; that's what pages are for. If no line on screen fits, the line starts on the
nearest one that does, above or below, counted from the edge of the screen (the fewest lines to
scroll), and the text scrolls to it. If none in the chapter fits,
`M` does nothing and the footer says "No room for another note in this chapter".

In a chapter with no text, `M` does nothing.

## Picking a note

`M` with notes on screen opens the picker, like the Options menu: the text is dimmed and the top
note on screen is highlighted. The other notes stay dim. The highlighted note's anchor line is
highlighted in the text too, so you can see where it belongs.

| Key                  | What it does |
| -------------------- | ------------ |
| `↑` / `↓` (`w` / `s`) | Move the highlight to the previous or next note on screen. It doesn't wrap. |
| `↓` past the last note | Highlights **New note**, the last entry. |
| `Enter` / `→` (`d`)  | Edit the highlighted note. On **New note**: write a new note, as when no notes are on screen; with no room in the chapter, the picker closes and the footer says so. |
| `+` `-` `=`          | Turn the highlighted note's pages, to read it before choosing. |
| `Del`                | Delete the highlighted note. The footer asks first: "Delete this note?  y delete  n keep". It's saved at once. |
| `Esc` / `M`          | Close the picker (`q`, `←` and `Backspace` too, as in other windows). |

A note being changed opens on the page shown beside the text, in a box over the note.

## Keys in the entry box

Letters, including `m` and `M`, are text you type, never commands. `Ctrl` shortcuts are the
cross-platform defaults (macOS `Option`/`Alt` types Unicode characters unless configured as Meta);
`Alt` shortcuts work alongside them where supported.

| Key                   | What it does |
| --------------------- | ------------ |
| `Enter`               | New line. |
| `Ctrl+S` / `Alt+M`    | Save and close. |
| `Esc`                 | Close without saving. If the text changed, the footer asks first: "Discard changes?  y discard  n keep editing". `Esc` there keeps editing too. |
| `Ctrl+C`              | Quit without saving the note. If the text changed, it asks the same question first. |
| `PgUp` / `PgDn`       | Previous or next page (`Alt+↑`/`↓` too). `PgDn` on the last page adds a new, empty page. |
| `Ctrl+X`              | Delete the page shown, asking first if it has text: "Delete this page?  y delete  n keep". The next page shows, or the one before if it was the last; a note's only page is emptied. Like any change, it's saved with `Ctrl+S`. |

- **Only `Ctrl+S` or `Alt+M` saves a note.** If the app is closed some other way while a note is
  being written (the window closed, the computer shut down), the changes are lost. The reading place
  is still saved, as now.
- Typing past line 8 moves what doesn't fit to the top of the next page, on a line of its own, or to
  a new page if this is the last one. Deleting text doesn't bring it back.
- Saving an empty page of a multi-page note drops that page without asking. Saving an existing note
  with all pages empty asks "Delete this note? y/n" first (an empty new note simply closes).
- You edit one note at a time. There's no key to jump to another note while the box is open.

## Mouse

- Clicking a note's text while reading, or in the picker, opens it for editing. The empty rest of
  its box is just margin. In the picker, clicking **New note** writes a new note.
- Clicking in the entry box moves the cursor there. Clicks outside it do nothing.
- Right click acts as `Esc`, as elsewhere, so it asks before discarding changes.
- Keys shown in the footer can be clicked, including `Ctrl+S` and the `y` and `n` of a question.
- The wheel scrolls the text as usual, over a note too. While the entry box is open it does nothing;
  in the picker it moves the highlight.

## The notes list

`m` opens a list of notes, as `b` does for bookmarks. Notes are never shown in the bookmark list.

- **Contextual scope** (same as bookmarks):
  - From the library: every book's notes.
  - From a book's chapter list or while reading: only that book's notes.
- Grouped by book, then chapter, in reading order. Opened while reading, it starts with the top note
  on screen highlighted.
- Each row shows the note's first line, not a piece of the book's text (for a chapter's only note,
  `Chapter — first line`, so the note's text still shows). That's the first line as written, up to
  its first line break, cut to the row's width, not the note's first line as wrapped in the margin.
- `Enter` goes to the note and records the jump, so `Tab` comes back. `Del` or `r` deletes it, after
  "Delete this note? · y delete · n keep" in the list's bottom border; the list stays open. `m` or
  `Esc` closes the list and returns to where it was opened.
- The library's and chapter list's footers offer `m notes` while notes are on.

## Building it

The existing text box (`src/tui/widgets.rs`) holds one line. Notes need a new multi-line box with
word wrap at 28 columns and 8-line pages.

Things in today's code to allow for:

- **Questions and clickable keys in the footer:** the footer's click targets are cleared while a window
  is open, and status messages have none. The entry box's footer (its hints, and its question) has to
  add its own after that. `hint_keys` only knows keys pressed without `Ctrl` or `Alt`, so it has to
  learn `Ctrl+S`. The notes list asks its question in its bottom border, which can be clicked already.
- **`Ctrl+C`** quits at the top of `Browser::on_key`, before any window sees it. The entry box has to
  get it first when there are changes.
- **`pages`** is the first array in any of the app's files, so reading it is new code. Commas, brackets
  and `#` inside the quotes belong to the note.

Six pull requests, each usable on its own. Each one that adds keys also adds them to the help.

1. **Showing notes:** the file, the Off/Left/Right option, the column position on every screen,
   drawing notes beside the text, and turning pages. Tried out with a notes file written by hand.
2. **Writing a new note:** the entry box, choosing the line, saving and discarding.
3. **Room for each note:** notes 28 columns wide, each taking a full box, and new notes placed only
   where they fit.
4. **Changing notes:** the picker, editing, deleting by emptying, and clicking notes.
5. **The notes list**, and the help rearranged into four pages: "Navigation & reading", "Bookmarks &
   notes" (with the entry box's keys), "Find & options" and "Mouse & text boxes". The second page
   already scrolls in a 24-row window, so notes don't go on the end of it.
6. **README, screenshot and GIF** (below), once the behavior has settled.

### README, screenshot and GIF

- **README:** add margin notes to the features, `m`/`M` beside `b`/`B`, and the window widths notes
  need.
- **GIF:** add a part that opens a page of *Anthem* with notes beside it, writes a short note and
  saves it. Until now the demo never opened a chapter, so the comment saying so in
  `docs/demo/demo.tape` changes too.
  - Project Gutenberg lists *Anthem* as in the public domain in the US. Before recording, compare the
    page with their text, and show a page of the story itself, not an introduction or other matter
    added to the CD's edition. Say under the GIF what the page is from.
  - Notes at Medium text width need a window 116 columns wide. `Set Width 1200` gave 115 columns,
    so the recording is now 1240 pixels wide (119 columns). The demo's settings set `text_width` to
    Medium and notes to Right, and `docs/demo/marginalia.toml` holds a sample note.
- **Screenshot:** record it again with the GIF. Both predate the new title bar and the centered
  library and chapter list.
- Recording needs `vhs` and `ttyd`.

## To settle by trying it

These are starting points, expected to change once they're in use:

- The gap between notes (one blank row), and whether notes need a border or rule to stand apart.
- Whether a full box for every note leaves the margin too sparse, and the 28-column width.
- The size of a page (8 lines) and the note's color.
- Where a new note's line starts (the first line on screen, or nearer the middle).
- Where **New note** is drawn in the picker (first try: the bottom row of the margin).
- How the library and chapter list look off center beside an empty margin.
- Whether text that overflows a page should go to the next page or a new one in between.
