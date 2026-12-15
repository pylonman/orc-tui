# Title bar while reading: plan

Status: all three parts built. Last updated 2026-12-15.

While reading, the title bar shows the book on the left, the chapter in the middle and the position
on the right. This plan fixes two faults in it, and raises the minimum window size:

1. **The chapter isn't centered.** It doesn't line up with the headings in the text below it.
2. **Things move while you scroll.** The position's numbers change width, which shifts the position
   display and the chapter title with it.

The library, the chapter list and the setup screens aren't affected: they show only a title, which
is already centered.

## Why it happens

`draw_title_bar` (`src/tui/widgets.rs`) centers the chapter in the gap between the book and the
position, not in the window. When one side is wider than the other, the title moves toward the
narrower side. The text is centered in the reader's column, which is centered in the window.

*We The Living*, Part One / 1, in a window 138 columns wide:

| Position shown           | Title's offset from the center |
| ------------------------ | ------------------------------ |
| `2/35  line 1/385`       | 2 columns left                 |
| `2/35  line 100/385`     | 3 columns left                 |
| `★ 2/35  line 100/385`   | 4 columns left                 |

A long book name pushes it the other way, and further. The worst case is 15 columns, and the
contents page of *The New Left* is 14 columns to the right.

## Part 1: center the chapter

- Center the title on the **text column**, with the same rounding the text uses, so it lines up
  with centered headings. A title and a heading can still differ by half a column when one has an
  odd number of letters and the other an even number.
- If the title would touch the book or the position there, slide it sideways only as far as needed
  to keep one column clear.
- The order in which parts get room stays as it is: position, then chapter title, then book.

## Part 2: keep the position still

- Pad the chapter number and the line number with spaces to the width of their totals, which don't
  change while you scroll:

  ```
   2/35  line   1/385
   2/35  line  10/385
   2/35  line 100/385
  ```

- Spaces rather than zeros (`02/35  line 001/385`): zeros add clutter to something meant to stay in
  the background.
- Always keep the star's two columns free, so nothing moves when a bookmark scrolls into view.

Part 1 alone keeps the title still in wide windows. Part 2 keeps the position itself still, and the
title too in windows where it has to slide.

## Part 3: a larger minimum window size

Below the minimum, ORC-TUI shows only "Window too small". The minimum was 24×8 and becomes
**75×24**.

- **Width, 75:** it's where the title bar starts to have enough room (see the table below), and the
  widest reading layouts need more than that anyway.
- **Height, 24:** many terminals open at 80×24 by default, including macOS Terminal, xterm and
  Alacritty. A taller minimum (30 was considered) would show people using those "Window too small"
  the first time they start ORC-TUI. Popups that don't fit in 24 rows already scroll.
- **What gets simpler:** the library title's two shorter forms are never needed at 75 columns, so
  they can go. Cutting chapter titles with "…" has to stay: the longest is 62 characters, and the
  position can take 25 columns.
- **Who it affects:** anyone reading in a narrow split. At 60 columns the app works today, with the
  text narrowed to fit; it would stop working there.

This doesn't depend on the other two parts, so it gets its own PR.

## How it works out with the real titles

Measured on 687 chapters. "Today" is at line 1 with no star, its best case.

| Window width | Centered today (within 1 column) | Centered with both parts (exactly) | Book cut or dropped: today → planned | Chapter title cut: today → planned |
| ------------ | -------------------------------- | ---------------------------------- | ------------------------------------ | ---------------------------------- |
| 75           | 305                              | 357                                | 150 → 218                            | 2 → 3                              |
| 80           | 326                              | 499                                | 79 → 138                             | 1 → 2                              |
| 100          | 324                              | 643                                | 4 → 9                                | 0 → 0                              |
| 120          | 323                              | 683                                | 0 → 0                                | 0 → 0                              |
| 138          | 323                              | 687                                | 0 → 0                                | 0 → 0                              |

(The line totals were taken from the 138-column layout, so the counts for narrower windows are
approximate.)

- From about 100 columns up, nearly every title is centered and almost nothing is lost.
- The cost is in narrow windows, where the reserved space comes out of the book and then the title.
  It isn't a new worst case: the last line of a chapter with a star showing takes the same room
  today. The plan makes that the room used all the time.

## Decisions (2026-12-15)

1. **The star stays in front of the position**, with its two columns always kept free.
2. **Narrow windows get no special rules.** The padding stays even when a chapter title has to be
   cut. Very small windows aren't worth much formatting effort; see Part 3.
3. **The title follows the text column**, also when margin notes move it off the window's center
   (see `marginalia.md`), so it stays above its headings.
4. **The minimum window size becomes 75×24.**

## Order of work

1. One PR for Parts 1 and 2: centering and padding.
2. One PR for Part 3: the minimum window size.

## What changes in the code

### PR 1: centering and padding

- `render_reader` (`src/tui/browse.rs`): also return the text column it drew in.
- `Browser::render` (`src/tui.rs`):
  - Format the two totals first and pad each number to its total's length (`{:>width$}`). An empty
    chapter then shows `0/0` with no special case.
  - When no bookmark is on screen, put two spaces where the star goes. The right part is then the
    same width for the whole chapter, and `draw_title_bar` needs no star rules.
- `draw_title_bar` (`src/tui/widgets.rs`): take the column to center on; the screens that show only a
  title pass the whole title row. The last step, centering in the gap, becomes the same sum
  `layout.rs` uses for centered text, then a clamp:

  ```rust
  let ideal = usize::from(column.x) + usize::from(column.width).saturating_sub(title_width) / 2;
  let x = ideal.clamp(lo, hi.saturating_sub(title_width));
  ```

  `clamp` panics if its lower bound is above its upper one. That can't happen here: the title is
  never wider than `room`, and the book gets at most `room - title_width - 1` columns, which leaves
  the one clear column that `lo` adds.

Tests:

- New: with a book and a position of different widths, the title is centered on the column.
- New: the title and the position stay in the same place from the first line to the last, with and
  without a star.
- New: when there isn't room, the title slides and keeps one column clear on each side.
- Keep: the test that draws the title bar at every width from 0 to 29, which also covers the clamp.
- Update: `the_title_bar_shows_the_book_chapter_and_position_while_reading` expects the position
  without padding.

### PR 2: minimum window size

- `MIN_SIZE` (`src/tui/widgets.rs`) becomes (75, 24).
- `LIBRARY_TITLES` becomes one title. `TitleBar::title` can then be a plain `&str`, without the
  one-item lists in `tui.rs`, `locate.rs` and `copy_screen.rs`.
- The Options menu no longer needs to scroll: its 8 entries always fit in 24 rows, with room for
  more. Remove `top` from `Overlay::Options`, and the test
  `a_short_window_scrolls_the_menu_only_at_its_edges` with it. The theme picker keeps its scrolling,
  because custom themes may make that list longer.

Tests:

- **The test that draws every screen at many sizes must get new sizes.** Its largest is 80×20, so
  with the new minimum it would still pass but only ever draw "Window too small". Use sizes just
  below, at and above 75×24, and a few larger ones. It's an ignored test that needs the real data,
  so run it by hand.
- The same goes for the small sizes in `locate.rs` and `copy_screen.rs` (24×8, 30×10, 40×12).
- `screen_row` (100×20) and the `draw_at(…, 20)` calls in `src/tui.rs` need 24 rows. The footer
  moves from row 19 to 23, and the loops over rows `0..20` become `0..24`.
- The test that shortens the library title in narrow windows goes, apart from its centering check.

Also found while building it:

- The help's layout for narrow windows, with the keys on a line of their own, can't appear at 75
  columns, so it goes too.
- A click on the "Window too small" note still acted on whatever had been drawn there. The note now
  clears what can be clicked.
