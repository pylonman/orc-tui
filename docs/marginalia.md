# Margin notes (marginalia): spec

Status: draft design, not built yet. Last reviewed 2026-12-04.

Margin notes are short notes you write beside the text while reading. They're kept in their own
file and drawn in the margin next to the place they belong to.

## Showing notes

- **Setting:** Off (the default), Left (notes on the left, text on the right) or Right. It's one
  setting for the whole app, saved in `settings.toml` and changed in the Options menu.
- **Full text width never shows notes.** Notes need a fixed width beside the text.
- **Note width:** 24 columns whatever the text width, so a page of a note holds the same text at
  any size. With a 4-column gap between them, and the 2 columns the reader already keeps at each
  outer edge (where the ★ and the ruler go), notes need the text width plus 32 columns:

  | Text width   | Window width needed |
  | ------------ | ------------------- |
  | Narrow (60)  | 92                  |
  | Medium (80)  | 112                 |
  | Wide (100)   | 132                 |

  They also need about 16 rows. The text and the notes are centered together as one block.
- **When there's no room** (window too small, or the text width changed to Full or too wide):
  notes switch to Off, and that is saved. Turning them on is refused until they fit. There's no
  "pause and resume after a resize".
  - The check runs when the Options menu closes, not on every text-width step, because stepping
    through the widths passes through Full.
  - A note being written is saved before notes switch off, unless it's empty.
- **Look:** notes are always single-spaced, whatever the line-spacing setting, in a dimmer color
  than the text.
- **Pages:** a note page is about 8 lines, and a note can have several pages.
- **Crowding:** notes whose boxes would overlap are combined when drawn. They are never combined
  in the file.

## Where a note belongs and how it's stored

- **Anchor:** a note is pinned to a (book, topic, paragraph, word) position, the same way
  bookmarks are.
- **File:** `marginalia.toml`, next to `bookmarks.toml` in the config folder. It holds flat
  `[[note]]` records written in book, chapter and position order, with comment headings for
  books and chapters. Each record has:
  - `book`, `topic`, `paragraph`, `word`: the anchor
  - `excerpt`: a short piece of the text where the note is, for reading the file by hand
  - `pages`: a TOML array of strings, one per page, in order. Line breaks inside a page are
    escaped by `settings::quote`/`unquote`.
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

## Keys while reading

| Key         | What it does |
| ----------- | ------------ |
| `m`         | With no notes on screen: make a new note (`↑`/`↓` move the anchor line before you type). With notes on screen: open the note picker (below). The text is dimmed while the picker or the entry box is open. When notes are Off, `m` does nothing. |
| `M`         | Open this book's notes list (matches `B` for bookmarks). |
| (deleting)  | Empty every page of a note and save (it asks "Delete this note? y/n"), or press `Del`/`r` on it in the notes list. |
| `+` `-` `=` | Cycle through the pages of the top note on screen. |

## Picking a note

`m` with notes on screen opens the picker, like the Options menu: the text is dimmed and the top
note on screen is highlighted. The other notes stay dim. The highlighted note's anchor line is
highlighted in the text too, so you can see where it belongs.

| Key                  | What it does |
| -------------------- | ------------ |
| `↑` / `↓` (`w` / `s`) | Move the highlight to the previous or next note on screen. It doesn't wrap. |
| `↓` past the last note | Highlights **New note**, the last entry. |
| `Enter` / `→` (`d`)  | Edit the highlighted note. On **New note**: place the anchor line for a new note, as when no notes are on screen. |
| `+` `-` `=`          | Turn the highlighted note's pages, to read it before choosing. |
| `Esc` / `m`          | Close the picker. |

- Notes combined because their boxes would overlap are picked one at a time: the highlight covers
  that note's own part of the combined box, and its anchor line.

## Keys in the entry box

Letters, including `m` and `M`, are text you type, never commands. `Ctrl` shortcuts are the
cross-platform defaults (macOS `Option`/`Alt` types Unicode characters unless configured as Meta);
`Alt` shortcuts work alongside them where supported.

| Key                   | What it does |
| --------------------- | ------------ |
| `Enter`               | New line. |
| `Ctrl+S` / `Alt+M`    | Save and close. Leaving the box any way other than `Esc` also saves. |
| `Esc`                 | Close without saving. If the text changed, the footer asks "Discard changes? y/n" first; `n` or `Esc` goes back to editing. |
| `PgUp` / `PgDn`       | Previous or next page (`Alt+↑`/`↓` too). `PgDn` on the last page adds a new, empty page. |

- Typing past line 8 flows onto a new page on its own.
- Saving an empty page of a multi-page note drops that page without asking. Saving an existing note
  with all pages empty asks "Delete this note? y/n" first (an empty new note simply closes).
- Quitting with `Ctrl+C`, or notes switching off for lack of room, saves the note too. These can't
  ask a question, so an existing note whose pages were all emptied is left as it was.
- You edit one note at a time. There's no key to jump to another note while the box is open.

## The notes list

`m` outside the reader — and `M` while reading — opens a list of notes, matching `b` / `B` for
bookmarks. Notes are never shown in the bookmark list.

- **Contextual scope** (same as bookmarks):
  - From the library: every book's notes.
  - From a book's chapter list or while reading (`M`): only that book's notes. From the chapter
    list, every book's notes are one `Esc` away, in the library.
- Grouped by book, then chapter, in reading order.
- Each row shows the note's first line, not a piece of the book's text (for a chapter's only note,
  `Chapter — first line`, so the note's text still shows).
- `Enter` goes to the note and records the jump, so `Tab` comes back. `Del` or `r` deletes it, after
  a `y/n`. `m`, `M`, or `Esc` closes the list and returns to where it was opened (the reader, if
  opened with `M`).

## Building notes

- The existing text box (`src/tui/widgets.rs`) holds one line. Notes need a new multi-line box with
  word wrap at 24 columns and 8-line pages.
- Help: margin notes go on page 2 beside bookmarks, and the note editor's keys on page 3 beside
  text boxes. Page 2 is already the longest (17 rows) and every page takes the longest page's
  height, so the extra rows make all three pages taller; on a 24-row window page 2 will scroll.
