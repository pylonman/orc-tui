# Keybindings & Help Menu: Current Behavior and Review Findings

Baseline: `main` at `91528cb` (post-`v1.3.1`, including `#92` per-book bookmarks and `#93`/`#94` moving "return to last reading place" from `m` to `l`).
Reviewed alongside the proposed margin-notes spec in `docs/marginalia.md` on 2026-12-04.

---

## Part 1: How Keybindings Currently Work

### 1.1 Event Dispatch Architecture

- **Main browser (`src/tui.rs`, `src/tui/input.rs`)**:
  - `run_browser` handles only `KeyEventKind::Press` (ignoring key releases/repeats).
  - `Browser::on_key` clears any footer status message and link-landing highlight, then checks in order:
    1. `Ctrl+C` → saves reading place and quits immediately (works even when an overlay is open).
    2. If an overlay is open → delegates to `on_overlay_key`.
    3. Shared movement/paging (`↑↓` / `w/s`, `PgUp`/`PgDn`/`z`/`x`/`Space`, `Home`/`End`/`g`/`G`).
    4. Global shortcuts (`q`, `o`, `i`, `h`, `t`, `l`, `f`, `n`/`N`, `Esc` to end search in Reader, `b`).
    5. Reader link keys (`Tab`, `Shift+Tab`, `Enter`).
    6. View-specific forward/back keys (`Enter`, `←`/`→`, `a`/`d`, `Esc`, `Backspace`).
- **Overlays (`on_overlay_key`)**:
  - Text-box overlays (`Find`, `DataFolder`) receive all keys directly so letters type instead of navigating.
  - Other overlays first process `↑↓` (`w`/`s`) and paging (except `Options`, which disables paging so `Space` can activate/toggle rows).
  - Non-text popups share `closes(k)`: `←` (`a`/`A`), `Esc`, `Backspace`, and lowercase `q`.
- **Standalone screens (`locate_screen`, `copy_screen`)**:
  - Run outside `Browser` with their own event loops and key handlers.

---

### 1.2 Alphabet Map (Browser, Outside Text Boxes)

| Key | Action | Case Handling |
| --- | --- | --- |
| `a` | Left (WASD) | Case-insensitive (`a` / `A`) |
| `b` | Reader: toggle bookmark. Library: all bookmarks. Chapters: this book's bookmarks. | Case-insensitive (`b` / `B`) |
| `c` | *(Free)* — `Ctrl+C` quits everywhere | — |
| `d` | Right (WASD) | Case-insensitive (`d` / `D`) |
| `e` | *(Free)* | — |
| `f` | Open Find (or return to Results when reading a Library/Book search match) | Case-insensitive (`f` / `F`) |
| `g` / `G` | Top (`g`) / Bottom (`G`) | **Case-sensitive** |
| `h` | Open Help (also closes Help) | Case-insensitive (`h` / `H`) |
| `i` | Open About (also closes About) | Case-insensitive (`i` / `I`) |
| `j` | *(Free)* | — |
| `k` | *(Free)* | — |
| `l` | Return to last reading place | Case-insensitive (`l` / `L`) |
| `m` / `M` | *(Reserved for Margin notes)* | Planned **case-sensitive** |
| `n` / `N` | Next (`n`) / Previous (`N`) search match (when a search is active, on any view) | **Case-sensitive** |
| `o` | Open Options (also closes Options) | Case-insensitive (`o` / `O`) |
| `p` | *(Free)* | — |
| `q` | Quit (when no overlay is open); close overlay (when one is open) | **Lowercase only** (`Q` ignored) |
| `r` | *(Free globally)* — Remove highlighted bookmark in Bookmarks list | Case-insensitive in list (`r` / `R`) |
| `s` | Down (WASD) | Case-insensitive (`s` / `S`) |
| `t` | Open Theme picker (also cancels Theme picker) | Case-insensitive (`t` / `T`) |
| `u` | *(Free)* | — |
| `v` | *(Free)* | — |
| `w` | Up (WASD) | Case-insensitive (`w` / `W`) |
| `x` | Page down | Case-insensitive (`x` / `X`) |
| `y` | *(Free)* — planned for `y/n` confirmations | — |
| `z` | Page up | Case-insensitive (`z` / `Z`) |

---

### 1.3 Shared Navigation & Paging (`src/tui/input.rs`)

| Keys | Action | Step Size |
| --- | --- | --- |
| `↑` / `w` / `W` | Move up / scroll up | 1 row/line |
| `↓` / `s` / `S` | Move down / scroll down | 1 row/line |
| `←` / `a` / `A` | Left / collapse / back / prev chapter | Context-dependent |
| `→` / `d` / `D` | Right / expand / open / next chapter | Context-dependent |
| `PgUp` / `z` / `Z` | Page up | Main views & Help: `body_height - 1`; list popups & About: 5 rows; Find checklist: 10 rows |
| `PgDn` / `x` / `X` / `Space` | Page down | Same as above (`Space` excluded in Options) |
| `Home` / `g` | Jump to top | Start of list/chapter |
| `End` / `G` | Jump to bottom | End of list/chapter |

---

### 1.4 View-Specific Keybindings

#### Library (`View::Library`)
- `Enter`: Toggle folder open/closed, or open highlighted book.
- `→` / `d`: Expand closed folder, or open book.
- `←` / `a` / `Esc` / `Backspace`: Collapse open folder with children, otherwise jump selection to parent folder.
- `b`: List all bookmarks.
- `f`: Find in the library (with book checklist).

#### Chapter List (`View::Chapters`)
- `Enter` / `→` / `d`: Open highlighted chapter in Reader (and save reading place).
- `←` / `a` / `Esc` / `Backspace`: Return to Library.
- `b`: List bookmarks in the open book only.
- `f`: Find in the open book (with chapter checklist).

#### Reader (`View::Reader`)
- `→` / `d`: Next chapter (saves place).
- `←` / `a`: Previous chapter (saves place); **on chapter 1**, returns to Chapter List.
- `Backspace`: Return to Chapter List (saves place).
- `Esc`: If a search is active, ends the search (clears highlights); otherwise saves place and returns straight to Library.
- `Tab` / `Shift+Tab`: Select next / previous link (page numbers in index/contents).
- `Enter`: Follow the currently selected link (if on screen).
- `b`: Toggle bookmark (removes the topmost visible bookmark on screen, or adds one at the top line).
- `f`: If reading a match from a Library/Book search, reopens the Results popup; otherwise opens chapter Find.
- `n` / `N`: Jump to next / previous match (when a search is active).

---

### 1.5 Overlay Keybindings

| Overlay | Navigation | Primary Actions | Close / Back |
| --- | --- | --- | --- |
| **Options** (`options.rs`) | `↑↓` / `w` `s` (no paging) | `←→` / `a` `d` change values (`→`/`d` opens sub-dialogs); `Enter` / `Space` toggle or open picker/sub-dialog | `Esc`, `Backspace`, `q`, `o` (`←` does **not** close) |
| **Theme picker** (`options.rs`) | `↑↓` / paging (live preview) | `Enter` saves theme | `t`, `←`/`a`, `Esc`, `Backspace`, `q` cancel & restore original |
| **Bookmarks** (`bookmark_list.rs`) | `↑↓` / paging | `→`/`d` open group or jump; `←`/`a` close group or leave; `Enter` toggle/jump; `Del` / `r` remove bookmark | `b`, `Esc`, `Backspace`, `q`, `←`/`a` at root |
| **Find prompt** (`find.rs`) | `Tab` / `Shift+Tab` cycle focus (Query → Options → Checklist); in Options/Checklist: `↑↓`/`w`/`s` (wraps), paging (10 rows in Checklist) | `Enter` run search from any focus; `Space`/`←`/`→`/`a`/`d` tick in Options/Checklist; `Alt+C` match case; `Alt+W` whole word; `Alt+A` all/none; in Query: `TextInput` keys | `Esc` cancels |
| **Search results** (`find.rs`) | `↑↓` / paging | `→`/`d`/`←`/`a`/`Enter` expand/collapse/jump to match | `Esc`, `Backspace`, `q`, `←`/`a` at root → **returns to Find prompt** |
| **Data folder** (`locate.rs`) | `TextInput` keys | `Enter` open folder; `Tab` copy CD (only when reading from a CD) | `Esc` → returns to Options |
| **Data found** (`locate.rs`) | *(None)* | `Enter` dismiss | `closes(k)` (`←`/`a`, `Esc`, `Backspace`, `q`) |
| **Help** (`help.rs`) | `↑↓` / paging (full window height) | — | `Enter`, `h`, `closes(k)` |
| **About** (`help.rs`) | `↑↓` / paging (5 rows) | — | `Enter`, `i`, `closes(k)` |

---

### 1.6 Text Box (`TextInput`, `src/tui/widgets.rs`)

Shared by Find query, Options › Data folder, and Locate screen:
- **Cursor movement**: `←`/`→`, `Home`/`End`, `Ctrl+A`/`Ctrl+E` (start/end), `Ctrl+B`/`Ctrl+F` (char back/forward), `Alt+B`/`Alt+F` and `Ctrl+←`/`Ctrl+→` and `Alt+←`/`Alt+→` (word back/forward).
- **Deletion**: `Backspace`/`Ctrl+H`, `Delete`/`Ctrl+D`, `Ctrl+W`/`Ctrl+Backspace`/`Alt+Backspace` (word back), `Alt+D` (word forward), `Ctrl+U`/`Ctrl+K` (to start/end).
- **Typing**: Regular characters (`types_char` allows Windows `AltGr` = `Ctrl+Alt`).

---

### 1.7 Standalone Screens

- **Locate screen (`src/tui/locate.rs`)**:
  - `↑`/`↓`, `Tab`/`Shift+Tab`: Move between `Read from the CD`, `Copy the CD`, and `Folder:` (no `w`/`s` because typing switches focus to `Folder:`).
  - `Enter`: Activate highlighted choice (open, mount, or copy).
  - Typing any printable character while on a CD choice switches focus to `Folder:` and inserts the character.
  - `Esc` / `Ctrl+C`: Quit.
- **Copy CD screen (`src/tui/copy_screen.rs`)**:
  - Before copy starts: `↑`/`↓`, `Tab`/`Shift+Tab` choose between "Just the data" and "Everything"; `Enter` starts copy (if enough free space); `Esc` / `Ctrl+C` goes back.
  - While copying: `Esc` / `Ctrl+C` cancels copy and deletes partial files.
  - *(Note: `w`/`s` are not bound here even though there is no text box.)*

---

### 1.8 Mouse (`src/tui/mouse.rs`, `locate.rs`, `copy_screen.rs`)

- **Wheel**: Scrolls 3 lines/rows up or down (works in main views and popups).
- **Left click**: Press-and-release on the same target activates it — highlights a list row on first click and opens on second; ticks checkboxes immediately; follows links in Reader; positions cursor in text boxes; presses any key named in footer or popup border hints.
- **Right click**: Acts like `Esc` (backs out / closes popup; never quits).
- **Button chords**: Hold Left + click Right = `PgDn`; Hold Right + click Left = `PgUp`.

---

### 1.9 Footer Hints (`src/tui.rs`)

`fit_hints` drops hints from the right when narrow, always keeping `h help`:
- **Library** (~58 chars): `↑↓ move  Enter open  b bookmarks  f find  o options  h help  q quit`
- **Chapters** (~77 chars): `↑↓ move  Enter read  Esc back  b bookmarks  f find  o options  h help  q quit`
- **Reader (normal)** (~93–104 chars + ~22-char position indicator): `↑↓ scroll  ←→ chapter  [Tab link | Enter follow]  b bookmark  f find  Esc library  o options  h help  q quit`
- **Reader (active search)**: `↑↓ scroll  n/N next/prev match  f results|refine  Esc end search  o options  h help  q quit`

---

## Part 2: Keybinding & Help Menu Review Findings

### 2.1 Modifier Consistency & Cross-Platform Realities

1. **No single rule for `Shift` yet**:
   - `g`/`G`, `n`/`N`, and `Tab`/`Shift+Tab` use `Shift` for **reverse / opposite direction**.
   - `q` is lowercase-only; `Q` does nothing.
   - All other letter keys (`w/a/s/d`, `z/x`, `b`, `f`, `h`, `i`, `l`, `o`, `t`, `r`) ignore `Shift`.
   - Proposed marginalia introduces `m`/`M` where `Shift` means **destructive delete** — which risks clashing with any future `Shift` = "open list" convention (see 2.2).
2. **`Alt+<letter>` on macOS**:
   - macOS Terminal.app and iTerm2 map `Option` (`Alt`) to special Unicode characters by default (`Option+M` → `µ`, `Option+N` → dead-key `˜`) unless "Option as Meta" is turned on.
   - In Find, `Alt+C`/`Alt+W`/`Alt+A` have `Tab` + `Space` and mouse clicks as fallbacks, so they degrade gracefully.
   - Any new text-entry mode (like marginalia's `Alt+M` save / `Alt+N` new page) should **not** rely on `Alt+<letter>` as the sole keyboard path — pairing with `Ctrl` shortcuts (e.g., `Ctrl+S`, `Ctrl+N`, which work reliably in raw mode on Linux/macOS/Windows) or clickable hints avoids locking out default macOS terminals.
3. **Avoid legacy-ambiguous `Ctrl`/`Shift` combinations**:
   - `Ctrl+I` (`Tab`), `Ctrl+J`/`Ctrl+M` (`Enter`), `Ctrl+H` (`Backspace`), `Shift+Space`, and `Ctrl+Enter`/`Shift+Enter` are not reliably distinct across standard terminals.

### 2.2 Context-Sensitive Actions & Fast Navigation Gaps

1. **`b`/`B` (Bookmarks) vs `m`/`M` (Margin Notes) symmetry**:
   - In Library and Chapters, `b` and `m` are naturally symmetric (all vs. current book).
   - In Reader, there is a key design fork:
     - **Option 1 (`Shift` = open list from Reader)**: `b` toggles bookmark, `B` opens bookmarks list; `m` creates/edits note, `M` opens notes list. Lets the reader jump to any bookmark or note in one keypress without leaving the chapter. (Note deletion then lives in the note list via `Del`/`r` and/or inside the note editor.)
     - **Option 2 (`Shift` = delete/remove in place)**: `m` creates/edits note, `M` deletes note on screen; `b` adds/toggles bookmark (or `B` removes). Symmetric for in-place editing, but requires `Backspace` → `b`/`m` to open either list from Reader.
   - Mixing the two (e.g., `B` = open list, `M` = delete) would break muscle memory.
2. **No "jump back" after following a link, match, or bookmark**:
   - Following a page link from a book's index (`Tab` → `Enter`) jumps to that page, but `Backspace` goes to Chapters and `Esc` goes to Library; `l` returns to `saved_place`, which overwrites itself after 1 second (`SAVE_PLACE_AFTER`).
   - A 1-key jump-back history (back to the index/previous spot before the last jump) would significantly speed up reference reading.
3. **Minor behavioral discrepancies & undocumented keys**:
   - `←`/`a` on chapter 1 returns to Chapter List — handy, but undocumented in Help (which only says `→ D  ← A` = "Next or previous chapter").
   - `q` closes popups instead of quitting, and `o`/`t`/`h`/`i`/`b` toggle their own popup closed — good UX, undocumented in Help.
   - `n`/`N` work globally (even from Library/Chapters) whenever a search is active — undocumented in Help.
   - `Enter`/`Space` also change/activate rows in Options — Help only mentions `← →`.
   - `Esc` in Search Results returns to the Find prompt rather than closing directly — shown in the popup border hint, not mentioned in Help.
   - `TextInput` implements `Ctrl+D`, `Ctrl+H`, `Ctrl+Backspace`, `Alt+Backspace`, and `Alt+←→` beyond what Help lists (acceptable for brevity, worth being intentional about).
   - `copy_screen` accepts `↑`/`↓`/`Tab` but not `w`/`s` (minor; no text box is present there).
   - `j`/`k` are currently unbound — worth deciding explicitly whether to leave them free or alias them to `↓`/`↑`.

### 2.3 Help Menu (`src/tui/help.rs`) Findings

1. **Length & scroll discoverability**:
   - `HELP` currently has **8 sections / 33 rows** (~50+ rendered lines), so it already scrolls on most terminals; adding Margin notes will bring it to ~65 lines.
   - When Help overflows, there is no visual scroll position indicator (only the bottom hint changes from `Esc close` to `↑↓ PgUp PgDn scroll · Esc close`). Adding a scroll position indicator (title counter or subtle right-edge scrollbar) would make overflow obvious.
2. **Section ordering**:
   - `Mouse` (6 rows) currently sits at #4 of 8, between `Reading` and `Bookmarks`/`Find`, pushing core keyboard features below the fold on 24–35 row terminals.
   - Reordering to put everyday keyboard workflows first (`Moving around`, `Library & chapters`, `Reading`, `Bookmarks`, `[Margin notes]`, `Find`, `Options & app`) and reference sections last (`Mouse`, `Text boxes`) improves scannability.
3. **Key casing notation**:
   - `HELP` currently mixes uppercase keycaps for case-insensitive keys (`W S`, `Z X`, `D`, `A`, `R`) with case-sensitive pairs (`g G`, `n N`). For example, `Del  R` looks like `Shift+R` even though the bookmark hint says `Del/r remove`.
   - Standardizing on **lowercase for case-insensitive keys** (`w s`, `z x`, `a d`, `r`) and **uppercase (or `Shift+`) only when Shift is distinct** (`g  G`, `n  N`, `m  M`) removes the ambiguity.
4. **Wide-terminal layout option**:
   - On wide terminals (e.g., `>= 104` cols), a responsive 2-column Help layout could show all sections on one screen without scrolling, collapsing cleanly back to the single scrolling column on narrower windows.
5. **Footer hint priority**:
   - Chapters (~77 cols) and Reader (~93–104 cols + ~22-col position indicator) are already near/over 80–108 cols. Adding `m notes` / `m note` later will trigger `fit_hints` truncation, so the priority order of hints in `src/tui.rs` should be reviewed intentionally.

---

## Part 3: Marginalia Spec (`docs/marginalia.md`) Review Notes

Captured here for reference when work moves back to marginalia after keybindings/help are finalized:

1. **Valid TOML format**: Repeating `page = "..."` in one `[[note]]` table is invalid TOML. Use `pages = [...]` (multi-line array) or numbered keys (`page_1`, `page_2`).
2. **Multi-note targeting on screen**: If two notes are visible — especially on the same line or combined due to crowding — clarify how to add a second note without scrolling the first off-screen, and how to edit/delete/page the non-top note.
3. **Crowding / overlap behavior**: Clarify whether combined boxes stack (breaking the 8-line height) or re-paginate, how anchor lines stay distinguishable, and which note `m`/`M` target — or consider pushing lower boxes down instead of merging them.
4. **Resize auto-saving `Off`**: Live terminal drag-resizing fires many intermediate `Event::Resize` events, which would permanently overwrite `settings.toml` and close an in-progress note if width dips below the threshold. Treating `Left`/`Right` as a preferred side (simply hidden while too narrow or on `Full`) avoids this and removes the special-case delay in Options.
5. **macOS `Alt+M` / `Alt+N`**: Add a non-Alt save path (e.g., `Ctrl+S` + clickable hint) so default macOS Terminal users aren't blocked by `Option` typing Unicode characters.
6. **Minimum width vs. ruler/bookmark gutter**: `60 + 4 + 24 = 88` leaves 0 outer columns, causing the left ruler and `★` star (when notes are right) or right ruler (when notes are left) to vanish at exact minimum width. Also clarify whether 24 columns is inner text width or outer box width.
7. **Other details to specify**:
   - Behavior of pressing `m` while reading when margin notes are `Off`.
   - Visual highlight of the anchor line through dimmed text during new-note placement, and whether backspacing to empty re-enables `↑`/`↓` anchor movement.
   - Multi-page editing model (independent 8-line cards vs. continuous text paginated into 8-line views) and whether clearing an existing note's only page asks `y/n`.
   - Single-note chapters (`TreeRow::Single`) in the Notes list: show `Chapter — first line` (like Search Results) rather than hiding the note's text (as Bookmarks does).
   - Minor doc note: `docs/marginalia.md` line 103 cites `src/tui/input.rs` for the one-line text box (`TextInput` is in `src/tui/widgets.rs`), and line 105's `m` → `l` move is already completed (`#93`/`#94`).

---

## Open Decisions Before Reorganizing Keybindings & Help

1. **`b`/`B` and `m`/`M` symmetry**: `Shift` opens the Bookmarks/Notes list from Reader, or `Shift` removes/deletes in place?
2. **Help key notation**: Lowercase for case-insensitive letters (`w s`, `z x`, `r`) with uppercase for Shift (`g G`, `n N`), or explicit `Shift+`?
3. **Help layout**: Reordered single scrolling list with scroll indicator, or responsive 2-column layout on wide terminals with single-column fallback?
4. **Jump-back navigation**: Include a "jump back to previous place" key (for links/matches/bookmarks) in this pass, or defer?
5. **Navigation details**: Keep `WASD` + `z/x` only (leaving `j`/`k` free)? Keep `←`/`a` on chapter 1 returning to Chapter List?
