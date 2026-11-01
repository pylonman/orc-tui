//! The help and About windows.

use crate::settings;
use crate::theme::Theme;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use super::{Browser, Overlay};
use super::input::closes;
use super::locate::display_path;
use super::options::{option_index, Opt};
use super::widgets::{row_rect, wrap_plain};

/// The help window: sections of (keys, what they do), moving around first.
const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "Moving around",
        &[
            ("↑ ↓  W S", "Move up or down a row; scroll a line while reading"),
            ("PgUp  Z", "Page up"),
            ("PgDn  X  Space", "Page down"),
            ("Home  g", "Go to the top"),
            ("End  G", "Go to the bottom"),
            ("Esc", "Close a window, or go back"),
            ("m", "Return to your last reading place"),
        ],
    ),
    (
        "Library",
        &[
            ("→  D", "Open a folder, or a book's chapter list"),
            ("←  A  Esc  Backspace", "Close a folder, or go to the folder it is in"),
            ("Enter", "Open a book, or open or close a folder"),
        ],
    ),
    (
        "Chapter list",
        &[
            ("Enter  →  D", "Read the chapter"),
            ("←  A  Esc  Backspace", "Back to the library"),
        ],
    ),
    (
        "Reading",
        &[
            ("→  D", "Next chapter"),
            ("←  A", "Previous chapter; on the first chapter, back to the chapter list"),
            ("Backspace", "Back to the chapter list"),
            ("Esc", "Back to the library"),
        ],
    ),
    (
        "Mouse",
        &[
            ("Wheel", "Scroll"),
            ("Left click", "On a row of a list: highlight it; click it again to open it"),
            ("Left click", "On a checkbox: tick or untick it"),
            ("Left click", "On a key in the footer or at the bottom of a window: press it"),
            ("Left click", "In a text box: put the cursor there"),
            ("Right click", "Go back, like Esc"),
            ("Hold left, click right", "Page down"),
            ("Hold right, click left", "Page up"),
        ],
    ),
    (
        "Bookmarks",
        &[
            ("b", "While reading: add a bookmark, or remove the one on screen"),
            ("b", "In the library or chapter list: list the bookmarks"),
            ("→  D", "In the list: open a book or chapter, or go to the bookmark"),
            ("←  A", "In the list: close a book or chapter"),
            ("Enter", "In the list: open or close a book or chapter, or go to the bookmark"),
            ("Del  R", "In the list: remove the bookmark"),
        ],
    ),
    (
        "Find",
        &[
            ("f", "Find in the library, a book, or the chapter you're reading"),
            ("Enter", "In the find window: find"),
            ("Tab  Shift+Tab", "In the find window: move between the text box, the options and the checklist"),
            ("↑↓  W S", "In the options or the checklist: move"),
            ("Space  ←→  A D", "In the options or the checklist: tick or untick"),
            ("Alt+C  Alt+W", "Match case; whole word only"),
            ("Alt+A", "Tick all or none"),
            ("Ctrl+A  Ctrl+E", "In a text box: go to the start or end"),
            ("Ctrl+B  Ctrl+F", "In a text box: back or forward a character"),
            ("Alt+B  Alt+F", "In a text box: back or forward a word (also Ctrl+←→)"),
            ("Ctrl+W  Alt+D", "In a text box: delete the word before or after the cursor"),
            ("Ctrl+U  Ctrl+K", "In a text box: delete to the start or end"),
            ("→  D", "In the matches: open a book or chapter, or go to the match"),
            ("←  A", "In the matches: close a book or chapter"),
            ("Enter", "In the matches: open or close a book or chapter, or go to the match"),
            ("Esc", "In the matches: back to the find window"),
            ("n  N", "Next or previous match"),
            ("f", "While reading a match: back to the matches, or refine the search"),
            ("Esc", "While reading a match: end the search"),
        ],
    ),
    (
        "Options and more",
        &[
            ("o", "Options (theme, text width, line spacing and more)"),
            ("←  →", "In Options: change the highlighted setting"),
            ("t", "Choose a theme"),
            ("i", "About ORC-TUI"),
            ("h", "This help"),
            ("q  Ctrl+C", "Quit; your reading place is saved"),
        ],
    ),
];

impl Browser<'_> {
    /// Paragraphs of the About dialog: (text, style kind) where kind 0 = heading, 1 = body,
    /// 2 = muted detail.
    fn about_text(&self) -> Vec<(String, u8)> {
        let settings = settings::path().map(|p| display_path(&p)).unwrap_or_else(|| "(no config folder)".into());
        vec![
            (format!("ORC-TUI {}", env!("CARGO_PKG_VERSION")), 0),
            ("An unofficial, third-party reader for the data files of the Objectivism Research CD-ROM.".into(), 1),
            (
                "ORC-TUI is not affiliated with, endorsed by or supported by the publishers of the Objectivism \
                 Research CD-ROM or the copyright holders of its content."
                    .into(),
                1,
            ),
            (
                "It contains none of the CD's content and does not replace the original product. It reads the \
                 data files (OBJ.aaa and CNT.IDX) from your own copy of the CD; all texts remain the property \
                 of their copyright holders."
                    .into(),
                1,
            ),
            (format!("Data: {}", self.title_path), 2),
            (format!("Settings: {settings}"), 2),
            ("Written in Rust with ratatui.".into(), 2),
        ]
    }

    pub(super) fn render_about(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        // Wrap to the popup's text column: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 66);
        let text_width = width - 6;
        let mut lines: Vec<(String, Style)> = vec![(String::new(), theme.popup)];
        let mut prev_kind = None;
        for (text, kind) in self.about_text() {
            let style = match kind {
                0 => theme.popup.patch(theme.header),
                1 => theme.popup,
                _ => theme.popup.patch(theme.footer),
            };
            // Blank line between paragraphs; the muted detail lines stay together.
            if prev_kind.is_some() && !(kind == 2 && prev_kind == Some(2)) {
                lines.push((String::new(), theme.popup));
            }
            prev_kind = Some(kind);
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
                    lines.extend(wrap_plain(what, width.saturating_sub(2).max(1)).into_iter().map(|t| Line::styled(format!("  {t}"), theme.popup)));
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
        self.overlay = from_options.then_some(Overlay::Options { sel: option_index(Opt::About) });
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
