//! The options menu, the theme picker and the settings they change.

use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;
use crate::settings::Settings;
use super::{Browser, Overlay, Status};
use super::browse::LayoutKey;
use super::input::{closes, directions, Directions};
use super::mouse::Target;
use super::notes::Side;
use super::theme::{self, ColorMode, Theme};
use super::widgets::{cut_end, display_path, follow, row_rect, step_round, TextInput};

/// Reading column widths offered in the options menu: (settings value, columns, label).
/// None means the full terminal width.
pub(super) const TEXT_WIDTHS: [(&str, Option<usize>, &str); 4] = [
    ("narrow", Some(60), "Narrow (60)"),
    ("medium", Some(80), "Medium (80)"),
    ("wide", Some(100), "Wide (100)"),
    ("full", None, "Full width"),
];

/// "wide", the original fixed width.
const DEFAULT_TEXT_WIDTH: usize = 2;

/// The settings the options menu changes, saved in the `[ui]` group of the settings file. These
/// two functions are the only places that know their names and values there.
pub(super) struct Prefs {
    pub(super) themes: Vec<Theme>,
    /// Index into `themes`.
    pub(super) theme: usize,
    /// Index into TEXT_WIDTHS.
    pub(super) text_width: usize,
    pub(super) double_spacing: bool,
    /// Faint lines marking the edges of the reading column.
    pub(super) ruler: bool,
    pub(super) hide_page_markers: bool,
    /// Which margin the notes go in, or Off.
    pub(super) margin_notes: Side,
    /// Read chapters from OBJ.aaa as they're needed rather than keeping all the text in memory
    /// (`Title::set_reduced`).
    pub(super) reduced_memory: bool,
}

impl Prefs {
    /// What the reader's layout depends on, for a reading column `width` wide.
    pub(super) fn layout_key(&self, width: usize) -> LayoutKey {
        LayoutKey { width, hide_page_markers: self.hide_page_markers, double_spacing: self.double_spacing }
    }

    /// Reads the preferences from the settings; missing or unknown values give the defaults.
    /// `ui.colors` (truecolor or 256) overrides the detected colour support; it isn't in the menu.
    pub(super) fn load(settings: &Settings) -> Prefs {
        let mode = match settings.get("ui.colors") {
            Some("truecolor" | "24bit") => ColorMode::TrueColor,
            Some("256") => ColorMode::Indexed256,
            _ => ColorMode::detect(),
        };
        let themes = theme::all(mode);
        let theme = settings.get("ui.theme").and_then(|name| themes.iter().position(|t| t.name.eq_ignore_ascii_case(name))).unwrap_or(0);
        Prefs {
            themes,
            theme,
            text_width: settings.get("ui.text_width").and_then(|v| TEXT_WIDTHS.iter().position(|w| w.0 == v)).unwrap_or(DEFAULT_TEXT_WIDTH),
            double_spacing: settings.get("ui.line_spacing") == Some("double"),
            ruler: settings.get("ui.ruler") == Some("true"),
            hide_page_markers: settings.get("ui.hide_page_markers") == Some("true"),
            margin_notes: Side::ALL.into_iter().find(|s| settings.get("ui.margin_notes") == Some(s.key())).unwrap_or_default(),
            reduced_memory: settings.get("ui.reduced_memory") == Some("true"),
        }
    }

    /// Puts the preferences into `settings`, ready to be saved.
    fn store(&self, settings: &mut Settings) {
        let flag = |on: bool| if on { "true" } else { "false" };
        settings.set("ui.theme", &self.current_theme().name);
        settings.set("ui.text_width", TEXT_WIDTHS[self.text_width].0);
        settings.set("ui.line_spacing", if self.double_spacing { "double" } else { "single" });
        settings.set("ui.ruler", flag(self.ruler));
        settings.set("ui.hide_page_markers", flag(self.hide_page_markers));
        settings.set("ui.margin_notes", self.margin_notes.key());
        settings.set("ui.reduced_memory", flag(self.reduced_memory));
    }

    pub(super) fn current_theme(&self) -> &Theme {
        &self.themes[self.theme]
    }
}

/// Entries of the options menu.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Opt {
    Theme,
    TextWidth,
    LineSpacing,
    MarginNotes,
    Ruler,
    HidePageMarkers,
    ReducedMemory,
    DataFolder,
    About,
}

/// The options menu, in display order.
pub(super) const OPTIONS: [Opt; 9] = [
    Opt::Theme,
    Opt::TextWidth,
    Opt::LineSpacing,
    Opt::MarginNotes,
    Opt::Ruler,
    Opt::HidePageMarkers,
    Opt::ReducedMemory,
    Opt::DataFolder,
    Opt::About,
];

pub(super) fn option_index(o: Opt) -> usize {
    OPTIONS.iter().position(|&x| x == o).unwrap_or(0)
}

/// The options menu with `at` highlighted.
pub(super) fn options_menu(at: Opt) -> Overlay {
    Overlay::Options { sel: option_index(at) }
}

impl Browser<'_> {
    pub(super) fn render_options(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let inner = self.popup(f, area, "Options", "↑↓ select · ←→ change · Esc/o close", 46, OPTIONS.len() + 2);
        let Some(Overlay::Options { sel }) = self.overlay else { return };
        let width = usize::from(inner.width);
        let spread = |left: &str, right: &str| {
            let pad = width.saturating_sub(left.width() + right.width());
            format!("{left}{}{right}", " ".repeat(pad))
        };
        let check = |on: bool| if on { "x" } else { " " };
        for (i, opt) in OPTIONS.iter().enumerate() {
            let text = match opt {
                Opt::Theme => spread(" Theme", &format!("‹ {} › ", self.prefs.current_theme().name)),
                Opt::TextWidth => spread(" Text width", &format!("‹ {} › ", TEXT_WIDTHS[self.prefs.text_width].2)),
                Opt::LineSpacing => {
                    spread(" Line spacing", &format!("‹ {} › ", if self.prefs.double_spacing { "Double" } else { "Single" }))
                }
                Opt::MarginNotes => spread(" Margin notes", &format!("‹ {} › ", self.prefs.margin_notes.label())),
                Opt::Ruler => format!(" [{}] Visual ruler", check(self.prefs.ruler)),
                Opt::HidePageMarkers => format!(" [{}] Hide page markers", check(self.prefs.hide_page_markers)),
                Opt::ReducedMemory => format!(" [{}] Reduced memory", check(self.prefs.reduced_memory)),
                Opt::DataFolder => {
                    let shown = cut_end(&self.data_folder, width.saturating_sub(16).max(1));
                    spread(" Data folder", &format!("{shown} › "))
                }
                Opt::About => spread(" About ORC-TUI", "› "),
            };
            let style = if i == sel { theme.popup.patch(theme.selected) } else { theme.popup };
            f.render_widget(Paragraph::new(text).style(style), row_rect(inner, i));
            self.clicks.add(row_rect(inner, i), Target::Row(i));
        }
    }

    pub(super) fn render_picker(&mut self, f: &mut Frame, area: Rect, theme: &Theme) {
        let name_width = self.prefs.themes.iter().map(|t| t.name.chars().count()).max().unwrap_or(10);
        let swatch_width = self.prefs.themes.iter().map(|t| t.swatch.len() * 2).max().unwrap_or(0).max(18);
        let width = (name_width + swatch_width + 7).max(44);
        let inner = self.popup(f, area, "Theme", "↑↓ preview · Enter save · Esc cancel", width, self.prefs.themes.len() + 2);

        let visible = usize::from(inner.height).max(1);
        let sel = self.prefs.theme;
        let Some(Overlay::Themes { top, .. }) = self.overlay.as_mut() else { return };
        follow(sel, visible, top);
        for (k, i) in (*top..self.prefs.themes.len()).take(visible).enumerate() {
            let t = &self.prefs.themes[i];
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
        self.overlay = Some(Overlay::Themes { original: self.prefs.theme, top: 0, from_options });
    }

    /// Where the theme picker goes when it closes: back to the options menu, or nowhere.
    fn after_picker(&mut self) {
        let from_options = matches!(self.overlay, Some(Overlay::Themes { from_options: true, .. }));
        self.overlay = from_options.then_some(options_menu(Opt::Theme));
    }

    /// Closes the picker, keeping the highlighted theme and saving it.
    fn commit_picker(&mut self) {
        self.after_picker();
        let name = &self.prefs.current_theme().name;
        self.prefs.store(&mut self.settings);
        self.status = Some(match self.settings.save() {
            Ok(path) => Status::info(format!("Theme \"{name}\" saved to {}", display_path(&path))),
            Err(e) => Status::error(format!("Couldn't save settings: {e}")),
        });
    }

    /// Closes the picker and restores the theme that was active before it opened.
    fn cancel_picker(&mut self) {
        if let Some(Overlay::Themes { original, .. }) = self.overlay {
            self.prefs.theme = original;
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
        let Directions { left, right, .. } = directions(k);
        let activate = matches!(k.code, KeyCode::Enter | KeyCode::Char(' '));
        let step = if left { -1 } else { 1 };
        // ←/→ change the value on every row that has one, and → opens the others, so ←
        // never closes the menu: Esc or o does (q and Backspace too).
        match OPTIONS[sel] {
            Opt::Theme if activate => self.open_picker(true),
            Opt::Theme if left || right => self.cycle_theme(step),
            Opt::TextWidth if activate || left || right => self.cycle_text_width(step),
            Opt::LineSpacing if activate || left || right => self.toggle_line_spacing(),
            Opt::MarginNotes if activate || left || right => self.cycle_margin_notes(step),
            Opt::Ruler if activate || left || right => self.toggle_ruler(),
            Opt::HidePageMarkers if activate || left || right => self.toggle_page_markers(),
            Opt::ReducedMemory if activate || left || right => self.toggle_reduced_memory(),
            Opt::DataFolder if activate || right => {
                let on_cd = super::locate::on_disc(&self.data_path, &crate::orc::disc_folders());
                self.overlay = Some(Overlay::DataFolder { input: TextInput::new(&self.data_folder), message: None, on_cd });
            }
            Opt::About if activate || right => self.open_about(true),
            _ if matches!(k.code, KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q' | 'o' | 'O')) => {
                self.overlay = None;
            }
            _ => {}
        }
    }

    /// Saves the preferences, reporting a failure in the footer.
    fn save_prefs(&mut self) {
        self.prefs.store(&mut self.settings);
        if let Err(e) = self.settings.save() {
            self.status = Some(Status::error(format!("Couldn't save settings: {e}")));
        }
    }

    /// Width of the reading column for a terminal `term_width` columns wide.
    pub(super) fn reader_width(&self, term_width: u16) -> usize {
        let available = usize::from(term_width).saturating_sub(4);
        TEXT_WIDTHS[self.prefs.text_width].1.map_or(available, |w| w.min(available))
    }

    fn toggle_page_markers(&mut self) {
        self.prefs.hide_page_markers = !self.prefs.hide_page_markers;
        self.save_prefs();
    }

    /// Steps through the themes (wrapping round) from the options menu, and saves the choice.
    fn cycle_theme(&mut self, delta: i64) {
        self.prefs.theme = step_round(self.prefs.theme, delta, self.prefs.themes.len());
        self.save_prefs();
    }

    /// Steps through the text widths (wrapping round); the reader re-wraps when next drawn. If
    /// margin notes are on but don't fit beside the new width, the footer says why.
    fn cycle_text_width(&mut self, delta: i64) {
        self.prefs.text_width = step_round(self.prefs.text_width, delta, TEXT_WIDTHS.len());
        self.save_prefs();
        if let Some(why) = self.notes_hidden_reason() {
            self.status = Some(Status::info(why));
        }
    }

    fn toggle_line_spacing(&mut self) {
        self.prefs.double_spacing = !self.prefs.double_spacing;
        self.save_prefs();
    }

    /// Steps through Off, Left and Right (wrapping round). Notes that won't fit are chosen even so,
    /// and the footer says what they need.
    fn cycle_margin_notes(&mut self, delta: i64) {
        let at = Side::ALL.iter().position(|&s| s == self.prefs.margin_notes).unwrap_or(0);
        self.prefs.margin_notes = Side::ALL[step_round(at, delta, Side::ALL.len())];
        self.save_prefs();
        if let Some(why) = self.notes_hidden_reason() {
            self.status = Some(Status::info(why));
        }
    }

    fn toggle_ruler(&mut self) {
        self.prefs.ruler = !self.prefs.ruler;
        self.save_prefs();
    }

    /// Turns reduced memory mode on or off, at once, and saves the choice. If it can't be turned
    /// on, the text is still all in memory, so reading carries on and the footer says why; if it
    /// can't be turned off, the text is lost, and the data-lost window says so.
    fn toggle_reduced_memory(&mut self) {
        let on = !self.prefs.reduced_memory;
        if let Err(e) = self.title.set_reduced(on) {
            if on {
                self.status = Some(Status::error(format!("Couldn't turn on reduced memory: {e}")));
            } else {
                self.read_failed(e);
            }
            return;
        }
        self.prefs.reduced_memory = on;
        self.save_prefs();
        if self.status.is_none() {
            self.status = Some(Status::info(if self.prefs.reduced_memory {
                "Reduced memory: chapters are read from OBJ.aaa as they're opened"
            } else {
                "Reduced memory off: all the text is kept in memory"
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orc::Title;
    use crate::tui::test_support::browser;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn press(b: &mut Browser, code: KeyCode) {
        b.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn select(b: &mut Browser, opt: Opt) {
        b.overlay = Some(options_menu(opt));
    }

    fn on_row(b: &Browser, opt: Opt) -> bool {
        matches!(b.overlay, Some(Overlay::Options { sel, .. }) if sel == option_index(opt))
    }

    #[test]
    fn prefs_are_saved_and_loaded_unchanged() {
        let mut settings = Settings::default();
        settings.set("ui.colors", "256");
        let mut prefs = Prefs::load(&settings);
        let (theme, text_width) = (prefs.themes.len() - 1, TEXT_WIDTHS.len() - 1);
        (prefs.theme, prefs.text_width, prefs.double_spacing, prefs.ruler, prefs.hide_page_markers, prefs.reduced_memory) =
            (theme, text_width, true, true, true, true);
        prefs.margin_notes = Side::Left;
        prefs.store(&mut settings);
        let loaded = Prefs::load(&settings);
        assert_eq!(loaded.margin_notes, Side::Left);
        assert_eq!(Prefs::load(&Settings::default()).margin_notes, Side::Off, "off unless chosen");
        assert_eq!((loaded.theme, loaded.text_width), (theme, text_width));
        assert!(loaded.double_spacing && loaded.ruler && loaded.hide_page_markers && loaded.reduced_memory);
        assert!(!Prefs::load(&Settings::default()).reduced_memory, "off unless chosen");
        assert_eq!(settings.get("ui.colors"), Some("256"), "the colour override isn't in the menu, so it's kept as it was");
    }

    /// The menu doesn't scroll, so every entry must fit in the smallest window.
    #[test]
    fn the_whole_menu_fits_the_smallest_window() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        press(&mut b, KeyCode::Char('o'));
        let (width, height) = crate::tui::widgets::MIN_SIZE;
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).expect("test terminal");
        term.draw(|f| b.render(f)).expect("draw");
        for i in 0..OPTIONS.len() {
            let shown = (0..height).any(|y| b.clicks.at(width / 2, y) == Some(Target::Row(i)));
            assert!(shown, "entry {i} isn't on screen");
        }
    }

    #[test]
    fn arrows_change_values_and_never_close_the_menu() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        press(&mut b, KeyCode::Char('o'));
        assert!(on_row(&b, Opt::Theme));

        // Checkboxes toggle with either arrow.
        select(&mut b, Opt::Ruler);
        let ruler = b.prefs.ruler;
        press(&mut b, KeyCode::Right);
        assert_eq!(b.prefs.ruler, !ruler);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.prefs.ruler, ruler);
        select(&mut b, Opt::HidePageMarkers);
        let hide = b.prefs.hide_page_markers;
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.prefs.hide_page_markers, !hide);
        assert!(on_row(&b, Opt::HidePageMarkers), "← keeps the menu open");

        // Themes step both ways, wrapping round.
        select(&mut b, Opt::Theme);
        let (n, first) = (b.prefs.themes.len(), b.prefs.theme);
        press(&mut b, KeyCode::Left);
        assert_eq!(b.prefs.theme, (first + n - 1) % n);
        press(&mut b, KeyCode::Right);
        assert_eq!(b.prefs.theme, first);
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

    /// A data folder with wide characters (2 columns each) still ends at the row's right edge.
    #[test]
    fn a_wide_data_folder_fits_its_row() {
        use ratatui::{backend::TestBackend, Terminal};
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.data_folder = "/home/ユーザー/ORC".into();
        select(&mut b, Opt::DataFolder);
        let mut term = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
        term.draw(|f| b.render(f)).expect("draw");
        let buf = term.backend().buffer();
        let rows: Vec<String> = (0..30).map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect()).collect();
        let row = rows.iter().find(|r| r.contains("Data folder")).expect("the row");
        assert!(row.contains("/ORC › "), "{row}");
    }
}
