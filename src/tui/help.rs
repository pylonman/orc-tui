//! The help and About windows.

use crate::settings;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use super::{Browser, Overlay};
use super::input::closes;
use super::options::{options_menu, Opt};
use super::theme::Theme;
use super::widgets::{display_path, row_rect, wrap_plain};

/// The help window: sections of (keys, what they do), moving around first.
#[rustfmt::skip]
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Moving around",
        &[
            ("↑ ↓  W S", "Move; scroll a line while reading"),
            ("PgUp PgDn  Z X", "Page up or down (Space pages down too)"),
            ("Home End  g G", "Go to the top or bottom"),
            ("Esc  Backspace", "Close a window, or go back"),
            ("l", "Return to your last reading place"),
        ],
    ),
    (
        "Library and other lists",
        &[
            ("→  D", "Open"),
            ("←  A", "Close, or go up a level"),
            ("Enter", "Open or close; on a chapter, bookmark or match, go to it"),
        ],
    ),
    (
        "Reading",
        &[
            ("→ D  ← A", "Next or previous chapter"),
            ("Tab  Shift+Tab", "Select the next or previous link: the page numbers in a book's index or contents"),
            ("Enter", "Go to the selected link's page"),
            ("Backspace", "Back to the chapter list"),
            ("Esc", "Back to the library"),
        ],
    ),
    (
        "Mouse",
        &[
            ("Wheel", "Scroll"),
            ("Left click", "Interact; click a list row once to highlight it, again to open it"),
            ("Left click", "On a link while reading: go to its page"),
            ("Right click", "Go back, like Esc"),
            ("Hold L, click R", "Page down"),
            ("Hold R, click L", "Page up"),
        ],
    ),
    (
        "Bookmarks",
        &[
            ("b", "While reading: add a bookmark, or remove the one on screen"),
            ("b", "In the library: list all the bookmarks"),
            ("b", "In a book's chapter list: list that book's bookmarks"),
            ("Del  R", "Remove the highlighted bookmark"),
        ],
    ),
    (
        "Find",
        &[
            ("f", "Find in the library, a book, or the chapter you're reading"),
            ("Tab  Shift+Tab", "Move between the text box, the options and the checklist"),
            ("Space  ← →", "Tick or untick"),
            ("Alt+C  Alt+W", "Match case; whole word only"),
            ("Alt+A", "Tick all or none"),
            ("n  N", "Next or previous match"),
            ("f", "While reading a match: back to the matches"),
            ("Esc", "While reading a match: end the search"),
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
    (
        "Options and more",
        &[
            ("o", "Options (← → change a setting)"),
            ("t", "Choose a theme"),
            ("i", "About ORC-TUI"),
            ("h", "This help"),
            ("q  Ctrl+C", "Quit; your reading place is saved"),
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
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 66);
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

    /// Lines of the help window for a text column `width` wide: a heading per section, then each
    /// shortcut with its keys in a column on the left (or on a line of their own when narrow).
    fn help_lines(theme: &Theme, width: usize) -> Vec<Line<'static>> {
        let heading = theme.popup.patch(theme.folder).add_modifier(Modifier::BOLD);
        let keys_style = theme.popup.patch(theme.header);
        let key_width = HELP.iter().flat_map(|(_, rows)| rows.iter().map(|(k, _)| k.chars().count())).max().unwrap_or(0) + 2;
        let side_by_side = width >= key_width + 24;
        let mut lines = vec![Line::default()];
        for (i, (section, rows)) in HELP.iter().enumerate() {
            if i > 0 {
                lines.push(Line::default());
            }
            lines.push(Line::styled(*section, heading));
            for (keys, what) in rows.iter() {
                if side_by_side {
                    for (j, text) in wrap_plain(what, width - key_width).into_iter().enumerate() {
                        let keys = if j == 0 { *keys } else { "" };
                        lines.push(Line::from(vec![
                            Span::styled(format!("{keys:<key_width$}"), keys_style),
                            Span::styled(text, theme.popup),
                        ]));
                    }
                } else {
                    lines.push(Line::styled(*keys, keys_style));
                    lines.extend(
                        wrap_plain(what, width.saturating_sub(2).max(1)).into_iter().map(|t| Line::styled(format!("  {t}"), theme.popup)),
                    );
                }
            }
        }
        lines.push(Line::default());
        lines
    }

    pub(super) fn render_help(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Like About: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 96);
        let lines = Self::help_lines(theme, width - 6);
        let fits = lines.len() + 2 <= usize::from(area.height).saturating_sub(2);
        let hint = if fits { "Esc close" } else { "↑↓ PgUp PgDn scroll · Esc close" };
        let inner = self.popup(f, area, "Keys and mouse", hint, width, lines.len() + 2);
        let visible = usize::from(inner.height).max(1);
        let Some(Overlay::Help { scroll }) = self.overlay.as_mut() else { return };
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

    /// Keys in the help window, after scrolling and paging.
    pub(super) fn on_help_key(&mut self, k: &KeyEvent) {
        if matches!(k.code, KeyCode::Enter | KeyCode::Char('h' | 'H')) || closes(k) {
            self.overlay = None;
        }
    }
}
