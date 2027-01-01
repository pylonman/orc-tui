//! The help and About windows.

use crate::settings;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use super::{Browser, Overlay};
use super::input::{closes, directions, plain_letter, Directions};
use super::options::{options_menu, Opt};
use super::theme::Theme;
use super::widgets::{display_path, row_rect, wrap_plain};

type HelpSection = (&'static str, &'static [(&'static str, &'static str)]);

/// The help window, split into logical pages: (page title, sections of (keys, what they do)).
/// Case-insensitive letter keys are shown lowercase; uppercase means Shift is required.
#[rustfmt::skip]
pub(super) const HELP_PAGES: &[(&str, &[HelpSection])] = &[
    (
        "Navigation & reading",
        &[
            (
                "Moving around",
                &[
                    ("↑ ↓  w s", "Move; scroll a line while reading"),
                    ("PgUp PgDn  z x", "Page up or down"),
                    ("Home End  e c", "Go to the top or bottom"),
                    ("l", "Return to where you left off, even after quitting"),
                    ("Esc  Backspace", "Close a window, or go back"),
                ],
            ),
            (
                "Library and chapters",
                &[
                    ("→  d", "Open"),
                    ("←  a  Esc", "Close, or go up a level; from chapters, back to the library"),
                    ("Enter", "Open or close; on a chapter, bookmark or match, go to it"),
                ],
            ),
            (
                "Reading",
                &[
                    ("→ d  ← a", "Next or previous chapter (← on chapter 1: chapters)"),
                    ("r  R", "Select the next or previous link (index or contents)"),
                    ("Enter", "Go to the selected link's page"),
                    ("Tab  Shift+Tab", "Back or forward through the places you've been this session"),
                    ("Esc  Backspace", "Back to the chapter list"),
                ],
            ),
        ],
    ),
    (
        "Bookmarks & notes",
        &[
            (
                "Bookmarks",
                &[
                    ("b", "The bookmarks: all in the library, this book's in a book"),
                    ("B", "While reading: add a bookmark here"),
                    ("Del  r", "Remove the highlighted bookmark (b while reading highlights it)"),
                ],
            ),
            (
                "Margin notes (turned on in Options)",
                &[
                    ("m", "The notes: all in the library, this book's in a book"),
                    ("M", "While reading: write a note, or pick one on screen to change"),
                    ("+  -", "While reading: turn the pages of a note"),
                    ("Del  r", "Delete the highlighted note (Del in the picker, both in the list)"),
                ],
            ),
            (
                "Writing a note",
                &[
                    ("↑ ↓  Enter", "Choose the line a new note goes beside, then start writing"),
                    ("Ctrl+S  Alt+M", "Save the note and close it"),
                    ("Esc", "Close it, asking first if anything changed"),
                    ("PgUp  PgDn", "The note's pages; PgDn on the last adds one"),
                    ("Ctrl+X", "Delete the page shown"),
                ],
            ),
        ],
    ),
    (
        "Find & options",
        &[
            (
                "Find",
                &[
                    ("f", "Find in the library, a book, or the chapter you're reading"),
                    ("Tab  Shift+Tab", "Move between the text box, the options and the checklist"),
                    ("Space  ← →", "Tick or untick"),
                    ("Alt+C  Alt+W", "Match case; whole word only"),
                    ("Alt+A", "Tick all or none"),
                    ("n  N", "Next or previous match (works from any screen)"),
                    ("f", "While reading a match: back to the matches"),
                    ("Esc  Backspace", "End search while reading; in matches: back to Find"),
                ],
            ),
            (
                "Options and more",
                &[
                    ("o", "Options (← → or Space change a setting)"),
                    ("t", "Choose a theme"),
                    ("i", "About ORC-TUI"),
                    ("h", "This help (← → or 1–4 turn pages)"),
                    ("q  Ctrl+C", "Close a window (q), or quit (saving your place)"),
                ],
            ),
        ],
    ),
    (
        "Mouse & text boxes",
        &[
            (
                "Mouse",
                &[
                    ("Wheel", "Scroll"),
                    ("Left click", "Interact; click a list row once to highlight, again to open"),
                    ("Left click", "On a link while reading: go to its page"),
                    ("Left click", "On a margin note: change it"),
                    ("Right click", "Go back, like Esc"),
                    ("Hold L, click R", "Page down"),
                    ("Hold R, click L", "Page up"),
                ],
            ),
            (
                "Text boxes",
                &[
                    ("Ctrl+A  Ctrl+E", "Start or end"),
                    ("Ctrl+B  Ctrl+F", "Back or forward a character"),
                    ("Alt+B  Alt+F", "Back or forward a word (also Ctrl+←→)"),
                    ("Ctrl+W  Alt+D", "Delete the word before or after the cursor"),
                    ("Ctrl+U  Ctrl+K", "Delete to the start or end"),
                ],
            ),
        ],
    ),
];

/// How a paragraph of the About dialog is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AboutStyle {
    Heading,
    Body,
    /// Muted; consecutive details aren't separated by a blank line.
    Detail,
}

impl Browser<'_> {
    /// Paragraphs of the About dialog, with their styles.
    fn about_text(&self) -> Vec<(String, AboutStyle)> {
        use AboutStyle::{Body, Detail, Heading};
        let settings = settings::path().map(|p| display_path(&p)).unwrap_or_else(|| "(no config folder)".into());
        vec![
            (format!("ORC-TUI {}", env!("CARGO_PKG_VERSION")), Heading),
            ("An unofficial, third-party reader for the data files of the Objectivism Research CD-ROM.".into(), Body),
            (
                "ORC-TUI is not affiliated with, endorsed by or supported by the publishers of the Objectivism \
                 Research CD-ROM or the copyright holders of its content."
                    .into(),
                Body,
            ),
            (
                "It contains none of the CD's content and does not replace the original product. It reads the \
                 data files (OBJ.aaa and CNT.IDX) from your own copy of the CD; all texts remain the property \
                 of their copyright holders."
                    .into(),
                Body,
            ),
            (format!("Data: {}", self.title_path), Detail),
            (format!("Settings: {settings}"), Detail),
            ("Written in Rust with ratatui.".into(), Detail),
        ]
    }

    pub(super) fn render_about(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Wrap to the popup's text column: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).min(66);
        let text_width = width - 6;
        let mut lines: Vec<(String, Style)> = vec![(String::new(), theme.popup)];
        let mut prev = None;
        for (text, kind) in self.about_text() {
            let style = match kind {
                AboutStyle::Heading => theme.popup.patch(theme.header),
                AboutStyle::Body => theme.popup,
                AboutStyle::Detail => theme.popup.patch(theme.footer),
            };
            // Blank line between paragraphs; the muted detail lines stay together.
            if prev.is_some() && !(kind == AboutStyle::Detail && prev == Some(AboutStyle::Detail)) {
                lines.push((String::new(), theme.popup));
            }
            prev = Some(kind);
            lines.extend(wrap_plain(&text, text_width).into_iter().map(|l| (l, style)));
        }
        lines.push((String::new(), theme.popup));

        let fits = lines.len() + 2 <= usize::from(area.height).saturating_sub(2);
        let hint = if fits { "Esc close" } else { "↑↓ scroll · Esc close" };
        let inner = self.popup(f, area, "About ORC-TUI", hint, width, lines.len() + 2);
        let visible = usize::from(inner.height).max(1);
        let Some(Overlay::About { scroll, .. }) = self.overlay.as_mut() else { return };
        *scroll = (*scroll).min(lines.len().saturating_sub(visible));
        for (k, (text, style)) in lines.iter().skip(*scroll).take(visible).enumerate() {
            f.render_widget(Paragraph::new(format!("  {text}")).style(*style), row_rect(inner, k));
        }
    }

    /// Lines of one help page for a text column `width` wide: a heading per section, then each
    /// shortcut with its keys in a column on the left.
    fn help_lines(sections: &[HelpSection], theme: &Theme, width: usize) -> Vec<Line<'static>> {
        let heading = theme.popup.patch(theme.folder).add_modifier(Modifier::BOLD);
        let keys_style = theme.popup.patch(theme.header);
        // Computed across all pages so the description column stays aligned as pages turn.
        let key_width = HELP_PAGES
            .iter()
            .flat_map(|(_, page)| page.iter())
            .flat_map(|(_, rows)| rows.iter().map(|(k, _)| k.chars().count()))
            .max()
            .unwrap_or(0)
            + 2;
        let mut lines = vec![Line::default()];
        for (i, (section, rows)) in sections.iter().enumerate() {
            if i > 0 {
                lines.push(Line::default());
            }
            lines.push(Line::styled(*section, heading));
            for (keys, what) in rows.iter() {
                for (j, text) in wrap_plain(what, width - key_width).into_iter().enumerate() {
                    let keys = if j == 0 { *keys } else { "" };
                    lines.push(Line::from(vec![Span::styled(format!("{keys:<key_width$}"), keys_style), Span::styled(text, theme.popup)]));
                }
            }
        }
        lines.push(Line::default());
        lines
    }

    pub(super) fn render_help(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Like About: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).min(96);
        let text_width = width - 6;
        let Some(Overlay::Help { page, .. }) = self.overlay else { return };
        let page = page.min(HELP_PAGES.len() - 1);
        let (page_title, sections) = HELP_PAGES[page];
        let lines = Self::help_lines(sections, theme, text_width);
        // Same frame height on every page so the popup doesn't jump as pages turn.
        let max_lines = HELP_PAGES.iter().map(|(_, s)| Self::help_lines(s, theme, text_width).len()).max().unwrap_or(lines.len());
        let fits = lines.len() + 2 <= usize::from(area.height).saturating_sub(2);
        let title = format!("Keys and mouse ({}/{}) · {page_title}", page + 1, HELP_PAGES.len());
        let hint = if fits { "←→ page · Esc/h close" } else { "←→ page · ↑↓ scroll · Esc/h close" };
        let inner = self.popup(f, area, &title, hint, width, max_lines + 2);
        let visible = usize::from(inner.height).max(1);
        let Some(Overlay::Help { page: cur_page, scroll }) = self.overlay.as_mut() else { return };
        *cur_page = page;
        *scroll = (*scroll).min(lines.len().saturating_sub(visible));
        for (k, line) in lines.into_iter().skip(*scroll).take(visible).enumerate() {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(line.spans);
            f.render_widget(Paragraph::new(Line::from(spans)).style(theme.popup), row_rect(inner, k));
        }
    }

    pub(super) fn open_about(&mut self, from_options: bool) {
        self.overlay = Some(Overlay::About { scroll: 0, from_options });
    }

    /// Closes the About dialog, returning to the options menu if it was opened from there.
    fn close_about(&mut self) {
        let from_options = matches!(self.overlay, Some(Overlay::About { from_options: true, .. }));
        self.overlay = from_options.then_some(options_menu(Opt::About));
    }

    /// Keys in the About window, after scrolling and paging.
    pub(super) fn on_about_key(&mut self, k: &KeyEvent) {
        match k.code {
            KeyCode::Enter | KeyCode::Char('i' | 'I') => self.close_about(),
            _ if closes(k) => self.close_about(),
            _ => {}
        }
    }

    /// Keys in the help window, after ↑/↓ scrolling: ←/→ (a/d), PgUp/PgDn (z/x) and 1–4 turn
    /// pages; Home/End (e/c) scroll within the page; Esc, Backspace, q, h and Enter close it.
    pub(super) fn on_help_key(&mut self, k: &KeyEvent) {
        let Directions { left, right, .. } = directions(k);
        let Some(Overlay::Help { page, scroll }) = self.overlay.as_mut() else { return };
        if right || matches!(k.code, KeyCode::PageDown | KeyCode::Char('x' | 'X')) {
            let next = (*page + 1).min(HELP_PAGES.len() - 1);
            if next != *page {
                *page = next;
                *scroll = 0;
            }
        } else if left || matches!(k.code, KeyCode::PageUp | KeyCode::Char('z' | 'Z')) {
            let next = page.saturating_sub(1);
            if next != *page {
                *page = next;
                *scroll = 0;
            }
        } else if let KeyCode::Char(c) = k.code {
            if let Some(target) = c.to_digit(10).and_then(|d| d.checked_sub(1)).map(|d| d as usize).filter(|&i| i < HELP_PAGES.len()) {
                if target != *page {
                    *page = target;
                    *scroll = 0;
                }
            } else if plain_letter(k, 'e') {
                *scroll = 0;
            } else if plain_letter(k, 'c') {
                *scroll = usize::MAX;
            } else if matches!(c, 'q' | 'h' | 'H') {
                self.overlay = None;
            }
        } else if k.code == KeyCode::Home {
            *scroll = 0;
        } else if k.code == KeyCode::End {
            *scroll = usize::MAX;
        } else if matches!(k.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace) {
            self.overlay = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Title;
    use crate::tui::test_support::{browser, screen_row};
    use ratatui::crossterm::event::KeyModifiers;

    #[test]
    fn h_opens_the_help_and_the_footer_says_so() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.status = None;
        let footer = screen_row(&mut b, 23);
        assert!(footer.contains("h help") && !footer.contains("last place"), "{footer}");
        for close in [KeyCode::Char('h'), KeyCode::Esc, KeyCode::Char('q'), KeyCode::Backspace] {
            b.on_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (1/4)")));
            // Right / PgDn turns pages without leaving; Left turns back without closing.
            b.on_key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 1, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (2/4)")));
            b.on_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 2, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (3/4)")));
            b.on_key(KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 3, scroll: 0 })));
            assert!((0..24).any(|y| screen_row(&mut b, y).contains("Keys and mouse (4/4)")));
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 1, scroll: 0 })));
            b.on_key(KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            // Left on page 1 stays open rather than closing.
            b.on_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
            assert!(matches!(b.overlay, Some(Overlay::Help { page: 0, scroll: 0 })));
            assert!(!b.on_key(KeyEvent::new(close, KeyModifiers::NONE)));
            assert!(b.overlay.is_none(), "{close:?} closes the help");
        }
    }
}
