//! Finding the ORC data: the folders searched, the locate-your-data screen and the Data folder prompt.

use crate::library::{self, TitleLocation};
use crate::settings::Settings;
use crate::title::Title;
use ratatui::{DefaultTerminal, Frame};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::widgets::{Block, Paragraph};
use std::io;
use std::path::{Path, PathBuf};
use super::{APP_NAME, Browser, Overlay};
use super::mouse::Target;
use super::options::{option_index, Opt, Prefs};
use super::theme::Theme;
use super::widgets::{row_rect, too_small, unofficial_tag, wrap_plain, TextInput};

/// Width of the explanatory text on the locate-your-data screen.
const MAX_PROSE_WIDTH: usize = 76;

/// A path typed by the user, with a leading "~" meaning the home folder.
fn expand_home(input: &str) -> PathBuf {
    let input = input.trim();
    match (input.strip_prefix('~'), std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(input),
    }
}

/// Opens OBJ.aaa and CNT.IDX in a folder typed by the user.
fn open_data(input: &str) -> Result<(Title, TitleLocation), String> {
    if input.trim().is_empty() {
        return Err("Type the folder that contains OBJ.aaa and CNT.IDX".into());
    }
    let path = expand_home(input);
    // In full, so the folder remembered still points here when started from another folder.
    let path = std::path::absolute(&path).unwrap_or(path);
    let loc = library::locate_title(&path).ok_or_else(|| format!("No OBJ.aaa / CNT.IDX found in {}", display_path(&path)))?;
    let title = Title::open(&loc.title).map_err(|e| format!("Couldn't read {}: {e}", display_path(&loc.title)))?;
    Ok((title, loc))
}

/// Remembers the folder data was opened from in `settings` (and saves them), so it is found first
/// next time.
fn remember_data_folder(settings: &mut Settings, loc: &TitleLocation) -> io::Result<()> {
    let folder = loc.title.parent().unwrap_or(&loc.title);
    settings.set_data_folder(&folder.to_string_lossy());
    settings.save().map(|_| ())
}

/// Folders searched for the data at startup: the one chosen last time, then the usual places.
/// Each folder appears once, though e.g. the current and the program's folder are often the same.
pub(super) fn data_search_folders(settings: &Settings) -> impl Iterator<Item = PathBuf> {
    let mut seen = Vec::new();
    settings.data_folder().map(PathBuf::from).into_iter().chain(library::default_search_folders()).filter(move |p| {
        let new = !seen.contains(p);
        if new {
            seen.push(p.clone());
        }
        new
    })
}

/// Shortens a path under the home directory to "~/...".
pub(super) fn display_path(p: &Path) -> String {
    match std::env::var_os("HOME").map(std::path::PathBuf::from) {
        Some(home) if !cfg!(windows) && p.starts_with(&home) => {
            format!("~/{}", p.strip_prefix(&home).unwrap_or(p).display())
        }
        _ => p.display().to_string(),
    }
}

impl Browser<'_> {
    /// Keys in the data-folder prompt: Enter opens the folder (the app then switches to it), Esc
    /// goes back to the options menu.
    pub(super) fn on_data_folder_key(&mut self, k: KeyEvent) {
        let Some(Overlay::DataFolder { input, message }) = &mut self.overlay else { return };
        match k.code {
            KeyCode::Esc => self.overlay = Some(Overlay::Options { sel: option_index(Opt::DataFolder) }),
            KeyCode::Enter => match open_data(&input.text) {
                Ok(data) => {
                    // This browser is dropped on the switch, so write down the reading place now.
                    self.save_place();
                    if let Err(e) = remember_data_folder(&mut self.settings, &data.1) {
                        self.status = Some((format!("Opened, but couldn't remember the folder: {e}"), true));
                    }
                    self.reload = Some(data);
                }
                Err(msg) => *message = Some(msg),
            },
            _ => {
                input.edit(&k);
                *message = None;
            }
        }
    }

    pub(super) fn render_data_folder(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(Overlay::DataFolder { input, message }) = &self.overlay else { return };
        let width = usize::from(area.width).saturating_sub(4).clamp(56, 80);
        let inner = self.popup(f, area, "Data folder", "Enter open · Esc cancel", width, 7);
        input.render(f, row_rect(inner, 1), "  Folder: ", theme.popup.patch(theme.header), theme.popup);
        self.clicks.add(row_rect(inner, 1), Target::Text(row_rect(inner, 1).x + 10));
        if let Some(msg) = message {
            f.render_widget(Paragraph::new(format!("  {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }
        let help = "  The folder containing OBJ.aaa and CNT.IDX; ~ is your home folder.";
        f.render_widget(Paragraph::new(help).style(theme.popup.patch(theme.footer)), row_rect(inner, 4));
    }
}

/// Shown when the data can't be found: asks for its folder until it opens (remembering the
/// choice) or the user quits with Esc.
pub(super) fn locate_screen(terminal: &mut DefaultTerminal) -> io::Result<Option<(Title, TitleLocation)>> {
    let mut settings = Settings::load();
    let prefs = Prefs::load(&settings);
    let theme = prefs.current_theme();
    let searched: Vec<String> = data_search_folders(&settings).map(|p| display_path(&p)).collect();
    let mut input = TextInput::new(settings.data_folder().unwrap_or_default());
    let mut message: Option<String> = None;
    loop {
        terminal.draw(|f| {
            let area = f.area();
            if too_small(f, theme.base) {
                return;
            }
            f.render_widget(Block::new().style(theme.base), area);
            let [header, rule1, body, rule2, footer] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
                Constraint::Length(1),
            ])
            .areas(area);
            let rule = "─".repeat(usize::from(area.width));
            f.render_widget(Paragraph::new(format!(" {APP_NAME} · Locate your ORC data")).style(theme.header), header);
            unofficial_tag(f, header, APP_NAME.len() + 24, theme);
            f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule1);
            f.render_widget(Paragraph::new(rule.as_str()).style(theme.rule), rule2);
            f.render_widget(Paragraph::new(" Enter open  Esc quit").style(theme.footer), footer);

            let width = usize::from(body.width).saturating_sub(4).min(MAX_PROSE_WIDTH);
            let column = Rect::new(body.x + 2, body.y + 1, width as u16, body.height.saturating_sub(1));
            let mut rows: Vec<(String, Style)> = Vec::new();
            let mut para = |text: &str, style: Style| {
                rows.extend(wrap_plain(text, width).into_iter().map(|l| (l, style)));
                rows.push((String::new(), style));
            };
            para(
                "ORC-TUI reads the data files from your own copy of the Objectivism Research CD-ROM, but couldn't find them.",
                Style::default(),
            );
            para(
                "Enter the location that contains OBJ.aaa and CNT.IDX, such as the CD-ROM drive or the folder they were copied to.  ORC-TUI remembers it for next time.",
                Style::default(),
            );
            let input_row = rows.len();
            rows.push((String::new(), Style::default()));
            rows.push((message.clone().unwrap_or_default(), theme.error));
            rows.push((String::new(), Style::default()));
            rows.push(("Looked in:".into(), theme.footer));
            rows.extend(searched.iter().map(|p| (format!("  {p}"), theme.footer)));
            for (i, (text, style)) in rows.iter().enumerate().take(usize::from(column.height)) {
                if i != input_row {
                    f.render_widget(Paragraph::new(text.as_str()).style(*style), row_rect(column, i));
                }
            }
            if input_row < usize::from(column.height) {
                input.render(f, row_rect(column, input_row), "Folder: ", theme.header, Style::default());
            }
        })?;
        if let Event::Key(k) = event::read()? {
            if k.kind != KeyEventKind::Press {
                continue;
            }
            let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
            match k.code {
                KeyCode::Esc => return Ok(None),
                _ if ctrl_c => return Ok(None),
                KeyCode::Enter => match open_data(&input.text) {
                    Ok(data) => {
                        let _ = remember_data_folder(&mut settings, &data.1);
                        return Ok(Some(data));
                    }
                    Err(msg) => message = Some(msg),
                },
                _ => {
                    input.edit(&k);
                    message = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_data_says_so_until_the_next_key() {
        let title = Title::empty();
        let mut b = Browser::new(&title, Path::new("OBJ.aaa"), Vec::new(), Settings::default());
        b.overlay = Some(Overlay::DataFolder { input: TextInput::new("no-orc-data-here"), message: None });
        b.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(b.reload.is_none());
        assert!(matches!(&b.overlay, Some(Overlay::DataFolder { message: Some(m), .. }) if m.starts_with("No OBJ.aaa")));
        b.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(&b.overlay, Some(Overlay::DataFolder { input, message: None }) if input.text == "no-orc-data-herex"));
    }

    #[test]
    fn searches_each_folder_once() {
        // The saved folder is also the current one, as when it was found there last time.
        let cwd = std::env::current_dir().unwrap();
        let mut settings = Settings::default();
        settings.set_data_folder(&cwd.to_string_lossy());
        let folders: Vec<_> = data_search_folders(&settings).collect();
        assert_eq!(folders[0], cwd);
        assert_eq!(folders.iter().filter(|&f| *f == cwd).count(), 1);
    }

    #[test]
    fn expands_the_home_folder() {
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = std::path::PathBuf::from(std::env::var_os(var).unwrap_or_default());
        assert_eq!(expand_home("~/ORC"), home.join("ORC"));
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("/mnt/cdrom"), std::path::PathBuf::from("/mnt/cdrom"));
        assert_eq!(expand_home("~user/x"), std::path::PathBuf::from("~user/x"));
    }
}
