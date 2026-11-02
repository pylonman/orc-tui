//! The options menu, the theme picker and the settings they change.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use super::{Browser, Overlay};
use super::input::{closes, directions};
use super::locate::display_path;
use super::mouse::Target;
use super::theme::Theme;
use super::widgets::{cut_end, follow, row_rect, TextInput};

/// Reading column widths offered in the options menu: (settings value, columns, label).
/// None means the full terminal width.
pub(super) const TEXT_WIDTHS: [(&str, Option<usize>, &str); 4] = [
    ("narrow", Some(60), "Narrow (60)"),
    ("medium", Some(80), "Medium (80)"),
    ("wide", Some(100), "Wide (100)"),
    ("full", None, "Full width"),
];

/// "wide", the original fixed width.
pub(super) const DEFAULT_TEXT_WIDTH: usize = 2;

/// Entries of the options menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Opt {
    Theme,
    TextWidth,
    LineSpacing,
    Ruler,
    HidePageMarkers,
    DataFolder,
    About,
}

/// The options menu, in display order.
pub(super) const OPTIONS: [Opt; 7] = [
    Opt::Theme,
    Opt::TextWidth,
    Opt::LineSpacing,
    Opt::Ruler,
    Opt::HidePageMarkers,
    Opt::DataFolder,
    Opt::About,
];

pub(super) fn option_index(o: Opt) -> usize {
    OPTIONS.iter().position(|&x| x == o).unwrap_or(0)
}

impl Browser<'_> {
    pub(super) fn render_options(&self, f: &mut Frame, area: Rect, theme: &Theme, sel: usize) {
        let inner = self.popup(f, area, "Options", "↑↓ select · ←→ change · Esc/o close", 46, OPTIONS.len() + 2);
        let width = usize::from(inner.width);
        let spread = |left: &str, right: &str| {
            let pad = width.saturating_sub(left.chars().count() + right.chars().count());
            format!("{left}{}{right}", " ".repeat(pad))
        };
        let check = |on: bool| if on { "x" } else { " " };
        // In a short window the menu scrolls to keep the highlighted entry in view.
        let top = (sel + 1).saturating_sub(usize::from(inner.height));
        for (i, opt) in OPTIONS.iter().enumerate().skip(top) {
            let text = match opt {
                Opt::Theme => spread(" Theme", &format!("‹ {} › ", self.themes[self.theme].name)),
                Opt::TextWidth => spread(" Text width", &format!("‹ {} › ", TEXT_WIDTHS[self.text_width].2)),
                Opt::LineSpacing => {
                    spread(" Line spacing", &format!("‹ {} › ", if self.double_spacing { "Double" } else { "Single" }))
                }
                Opt::Ruler => format!(" [{}] Visual ruler", check(self.ruler)),
                Opt::HidePageMarkers => format!(" [{}] Hide page markers", check(self.hide_page_markers)),
                Opt::DataFolder => {
                    let shown = cut_end(&self.data_folder, width.saturating_sub(16).max(1));
                    spread(" Data folder", &format!("{shown} › "))
                }
                Opt::About => spread(" About ORC-TUI", "› "),
            };
            let style = if i == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            f.render_widget(Paragraph::new(text).style(style), row_rect(inner, i - top));
            self.clicks.add(row_rect(inner, i - top), Target::Row(i));
        }
    }

    pub(super) fn render_picker(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let name_width = self.themes.iter().map(|t| t.name.chars().count()).max().unwrap_or(10);
        let swatch_width = self.themes.iter().map(|t| t.swatch.len() * 2).max().unwrap_or(0).max(18);
        let width = (name_width + swatch_width + 7).max(44);
        let inner = self.popup(f, area, "Theme", "↑↓ preview · Enter save · Esc cancel", width, self.themes.len() + 2);

        let visible = usize::from(inner.height).max(1);
        let sel = self.theme;
        let Some(Overlay::Themes { top, .. }) = self.overlay.as_mut() else { return };
        follow(sel, visible, top);
        for (k, i) in (*top..self.themes.len()).take(visible).enumerate() {
            let t = &self.themes[i];
            let mut spans = vec![Span::raw(format!(" {:<name_width$}  ", t.name))];
            if t.swatch.is_empty() {
                spans.push(Span::styled("terminal colours", theme.footer));
            } else {
                spans.extend(t.swatch.iter().map(|&c| Span::styled("██", Style::new().fg(c))));
            }
            let style = if i == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            f.render_widget(Paragraph::new(Line::from(spans)).style(style), row_rect(inner, k));
            self.clicks.add(row_rect(inner, k), Target::Row(i));
        }
    }

    pub(super) fn open_picker(&mut self, from_options: bool) {
        self.overlay = Some(Overlay::Themes { original: self.theme, top: 0, from_options });
    }

    /// Where the theme picker goes when it closes: back to the options menu, or nowhere.
    fn after_picker(&mut self) {
        let from_options = matches!(self.overlay, Some(Overlay::Themes { from_options: true, .. }));
        self.overlay = from_options.then_some(Overlay::Options { sel: option_index(Opt::Theme) });
    }

    /// Closes the picker, keeping the highlighted theme and saving it.
    fn commit_picker(&mut self) {
        self.after_picker();
        let name = self.themes[self.theme].name.clone();
        self.settings.set("ui.theme", &name);
        self.status = Some(match self.settings.save() {
            Ok(path) => (format!("Theme \"{name}\" saved to {}", display_path(&path)), false),
            Err(e) => (format!("Couldn't save settings: {e}"), true),
        });
    }

    /// Closes the picker and restores the theme that was active before it opened.
    fn cancel_picker(&mut self) {
        if let Some(Overlay::Themes { original, .. }) = self.overlay {
            self.theme = original;
        }
        self.after_picker();
    }

    /// Keys in the theme picker, after moving and paging.
    pub(super) fn on_picker_key(&mut self, k: &KeyEvent) {
        match k.code {
            KeyCode::Enter => self.commit_picker(),
            KeyCode::Char('t' | 'T') => self.cancel_picker(),
            _ if closes(k) => self.cancel_picker(),
            _ => {}
        }
    }

    /// Keys in the options menu, with entry `sel` highlighted, after moving up and down.
    pub(super) fn on_options_key(&mut self, k: &KeyEvent, sel: usize) {
        let (_, _, left, right) = directions(k);
        let activate = matches!(k.code, KeyCode::Enter | KeyCode::Char(' '));
        let step = if left { -1 } else { 1 };
        // ←/→ change the value on every row that has one, and → opens the others, so ←
        // never closes the menu: Esc or o does (q and Backspace too).
        match OPTIONS[sel] {
            Opt::Theme if activate => self.open_picker(true),
            Opt::Theme if left || right => self.cycle_theme(step),
            Opt::TextWidth if activate || left || right => self.cycle_text_width(step),
            Opt::LineSpacing if activate || left || right => self.toggle_line_spacing(),
            Opt::Ruler if activate || left || right => self.toggle_ruler(),
            Opt::HidePageMarkers if activate || left || right => self.toggle_page_markers(),
            Opt::DataFolder if activate || right => {
                self.data_input = TextInput::new(&self.data_folder);
                self.data_message = None;
                self.overlay = Some(Overlay::DataFolder);
            }
            Opt::About if activate || right => self.open_about(true),
            _ if matches!(k.code, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q' | 'o' | 'O')) => {
                self.overlay = None;
            }
            _ => {}
        }
    }

    /// Saves one setting, reporting a failure in the footer.
    fn save_setting(&mut self, key: &str, value: &str) {
        self.settings.set(key, value);
        if let Err(e) = self.settings.save() {
            self.status = Some((format!("Couldn't save settings: {e}"), true));
        }
    }

    /// Width of the reading column for a terminal `term_width` columns wide.
    pub(super) fn reader_width(&self, term_width: u16) -> usize {
        let available = usize::from(term_width).saturating_sub(4);
        TEXT_WIDTHS[self.text_width].1.map_or(available, |w| w.min(available))
    }

    fn toggle_page_markers(&mut self) {
        self.hide_page_markers = !self.hide_page_markers;
        self.save_setting("ui.hide_page_markers", if self.hide_page_markers { "true" } else { "false" });
        // Re-wrap the open chapter; relayout keeps the same text at the top.
        self.layout_width = None;
    }

    /// Steps through the themes (wrapping round) from the options menu, and saves the choice.
    fn cycle_theme(&mut self, delta: isize) {
        let n = self.themes.len() as isize;
        self.theme = (self.theme as isize + delta).rem_euclid(n) as usize;
        let name = self.themes[self.theme].name.clone();
        self.save_setting("ui.theme", &name);
    }

    /// Steps through the text widths (wrapping round); the reader re-wraps when next drawn.
    fn cycle_text_width(&mut self, delta: isize) {
        let n = TEXT_WIDTHS.len() as isize;
        self.text_width = (self.text_width as isize + delta).rem_euclid(n) as usize;
        self.save_setting("ui.text_width", TEXT_WIDTHS[self.text_width].0);
    }

    fn toggle_line_spacing(&mut self) {
        self.double_spacing = !self.double_spacing;
        self.save_setting("ui.line_spacing", if self.double_spacing { "double" } else { "single" });
        self.layout_width = None;
    }

    fn toggle_ruler(&mut self) {
        self.ruler = !self.ruler;
        self.save_setting("ui.ruler", if self.ruler { "true" } else { "false" });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use crate::title::Title;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use std::path::Path;

    fn press(b: &mut Browser, code: KeyCode) {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn select(b: &mut Browser, opt: Opt) {
        b.overlay = Some(Overlay::Options { sel: option_index(opt) });
    }

    fn on_row(b: &Browser, opt: Opt) -> bool {
        matches!(b.overlay, Some(Overlay::Options { sel }) if sel == option_index(opt))
    }

    #[test]
    fn arrows_change_values_and_never_close_the_menu() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        press(&mut b, KeyCode::Char('o'));
        assert!(on_row(&b, Opt::Theme));

        // Checkboxes toggle with either arrow.
        select(&mut b, Opt::Ruler);
        let ruler = b.ruler;
        press(&mut b, KeyCode::Right);
        assert_eq!(b.ruler, !ruler);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.ruler, ruler);
        select(&mut b, Opt::HidePageMarkers);
        let hide = b.hide_page_markers;
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.hide_page_markers, !hide);
        assert!(on_row(&b, Opt::HidePageMarkers), "← keeps the menu open");

        // Themes step both ways, wrapping round.
        select(&mut b, Opt::Theme);
        let (n, first) = (b.themes.len(), b.theme);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.theme, (first + n - 1) % n);
        press(&mut b, KeyCode::Right);
        assert_eq!(b.theme, first);
        assert!(on_row(&b, Opt::Theme));

        // Rows that open something ignore ← and open with →; ← comes back.
        for opt in [Opt::DataFolder, Opt::About] {
            select(&mut b, opt);
            press(&mut b, KeyCode::Left);
            assert!(on_row(&b, opt));
        }
        press(&mut b, KeyCode::Right);
        assert!(matches!(b.overlay, Some(Overlay::About { from_options: true, .. })));
        press(&mut b, KeyCode::Left);
        assert!(on_row(&b, Opt::About));

        // Esc and o close it.
        press(&mut b, KeyCode::Esc);
        assert!(b.overlay.is_none());
        press(&mut b, KeyCode::Char('o'));
        press(&mut b, KeyCode::Char('o'));
        assert!(b.overlay.is_none());
    }
}
