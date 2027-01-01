//! Finding and opening the ORC data: the folders searched, the Data folder prompt, and the windows that
//! say data was found or lost. The screen shown when there's none to open is `locate_screen`.

use crate::orc::{self, Setup, Source, Title, TitleLocation};
use crate::settings::Settings;
use ratatui::{DefaultTerminal, Frame};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use std::io;
use std::path::{Path, PathBuf};
use super::{Browser, Exit, Overlay, Status};
use super::input::closes;
use super::copy_screen::{copy_screen, Copied};
use super::mouse::Target;
use super::options::{options_menu, Opt};
use super::theme::Theme;
use super::widgets::{display_path, row_rect, wrap_plain};

/// A path typed by the user, with a leading "~" meaning the home folder.
pub(super) fn expand_home(input: &str) -> PathBuf {
    let input = input.trim();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty());
    match (input.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(input),
    }
}

/// Opens OBJ.aaa and CNT.IDX in a folder typed by the user, in reduced memory mode if `reduced`.
pub(super) fn open_data(input: &str, reduced: bool) -> Result<(Title, TitleLocation), String> {
    if input.trim().is_empty() {
        return Err("Type the folder that contains OBJ.aaa and CNT.IDX".into());
    }
    let path = expand_home(input);
    // In full, so the folder remembered still points here when started from another folder.
    let path = std::path::absolute(&path).unwrap_or(path);
    let loc = orc::locate_title(&path).ok_or_else(|| format!("No OBJ.aaa / CNT.IDX found in {}", display_path(&path)))?;
    let title = open_title(&loc, reduced)?;
    Ok((title, loc))
}

fn open_title(loc: &TitleLocation, reduced: bool) -> Result<Title, String> {
    Title::open(&loc.title, reduced).map_err(|e| format!("Couldn't read {}: {e}", display_path(&loc.title)))
}

/// What a search for the data came to.
pub(super) struct Search {
    /// The data from the first folder where it opened, and why that folder was searched.
    pub(super) found: Option<(Title, TitleLocation, Option<Source>)>,
    /// Why the first data that was there but wouldn't open didn't, if any came before.
    pub(super) failed: Option<String>,
}

/// Opens the data in the first of `folders` where it's found and opens, in reduced memory mode if
/// `reduced`.
pub(super) fn search_for_data(folders: impl Iterator<Item = (PathBuf, Option<Source>)>, reduced: bool) -> Search {
    let mut failed = None;
    for (folder, source) in folders {
        let Some(loc) = orc::locate_title(&folder) else { continue };
        match open_title(&loc, reduced) {
            Ok(title) => return Search { found: Some((title, loc, source)), failed },
            Err(why) => {
                failed.get_or_insert(why);
            }
        }
    }
    Search { found: None, failed }
}

/// Remembers the folder data was opened from in `settings` (and saves them), so it is found first
/// next time.
pub(super) fn remember_data_folder(settings: &mut Settings, loc: &TitleLocation) -> io::Result<()> {
    let folder = loc.title.parent().unwrap_or(&loc.title);
    settings.set_data_folder(&folder.to_string_lossy());
    settings.save().map(|_| ())
}

/// Folders searched for the data at startup: the one chosen last time (with no source), then the
/// folder ORC-TUI copies the CD to, then the usual places, with why each is searched. Each folder appears once, though e.g. the current and
/// the program's folder are often the same.
pub(super) fn data_search_folders(settings: &Settings) -> impl Iterator<Item = (PathBuf, Option<Source>)> {
    let mut seen = Vec::new();
    let saved = settings.data_folder().map(|f| (expand_home(f), None));
    let copy = crate::settings::data_dir().map(|d| (d, Some(Source::Copy)));
    saved.into_iter().chain(copy).chain(orc::default_search_folders().map(|(p, s)| (p, Some(s)))).filter(move |(p, _)| {
        let new = !seen.contains(p);
        if new {
            seen.push(p.clone());
        }
        new
    })
}

/// Why the data was found where it was, as a sentence for the found-data dialog.
pub(super) fn found_reason(source: &Source) -> String {
    let under = |setup: &Setup| match setup {
        Setup::Windows => String::new(),
        Setup::Wine(prefix) => format!(" under Wine ({})", display_path(prefix)),
        Setup::CrossOver(bottle) => format!(" in CrossOver bottle \"{bottle}\""),
    };
    let registry = |setup: &Setup| match setup {
        Setup::Windows => "the Windows registry".to_string(),
        Setup::Wine(prefix) => format!("Wine's registry in {}", display_path(prefix)),
        Setup::CrossOver(bottle) => format!("the registry of CrossOver bottle \"{bottle}\""),
    };
    match source {
        Source::Copy => "It's where ORC-TUI copies the CD to.".into(),
        Source::CurrentFolder => "It's the folder ORC-TUI was started from.".into(),
        Source::ProgramFolder => "It's the folder the ORC-TUI program is in.".into(),
        Source::DefaultInstall(setup) => format!("It's where the CD's setup installs the original viewer{}.", under(setup)),
        Source::Installed(setup) => format!("The CD's setup installed the original viewer there, according to {}.", registry(setup)),
        Source::SetupRunFrom(setup) => format!("The CD's setup was run from there, according to {}.", registry(setup)),
    }
}

impl Browser<'_> {
    /// Keys in the data-folder prompt: Enter opens the folder (the app then switches to it), Tab
    /// copies the CD the data is read from to this computer, if it's read from a CD, and Esc goes
    /// back to the options menu.
    pub(super) fn on_data_folder_key(&mut self, k: KeyEvent) {
        let Some(Overlay::DataFolder { input, message, on_cd }) = &mut self.overlay else { return };
        match k.code {
            KeyCode::Esc => self.overlay = Some(options_menu(Opt::DataFolder)),
            KeyCode::Tab if *on_cd => {
                // This browser is dropped if the copy is made, so write down the reading place now.
                self.save_place();
                self.exit = Some(Exit::CopyCd);
            }
            KeyCode::Enter => match open_data(&input.text, self.prefs.reduced_memory) {
                Ok(data) => {
                    // This browser is dropped on the switch, so write down the reading place now.
                    self.save_place();
                    if let Err(e) = remember_data_folder(&mut self.settings, &data.1) {
                        self.status = Some(Status::error(format!("Opened, but couldn't remember the folder: {e}")));
                    }
                    self.exit = Some(Exit::Open(Box::new(data)));
                }
                Err(msg) => *message = Some(msg),
            },
            _ => {
                input.edit(&k);
                *message = None;
            }
        }
    }

    /// Copies the CD the data is read from on the copy screen (Tab in Options › Data folder), and
    /// returns the copy, opened and remembered, to switch to. If the copy is cancelled or fails,
    /// it returns nothing, and this browser carries on where it was, in the Data folder prompt
    /// (saying why it failed).
    pub(super) fn copy_the_cd(&mut self, terminal: &mut DefaultTerminal) -> io::Result<Option<(Title, TitleLocation)>> {
        let copied = match orc::locate_title(&self.data_path) {
            Some(from) => copy_screen(terminal, self.prefs.current_theme(), &from, self.prefs.reduced_memory)?,
            None => Copied::Failed(format!("No OBJ.aaa / CNT.IDX found in {} any more", self.data_folder)),
        };
        Ok(match copied {
            Copied::Done(copy) => {
                let folder = display_path(copy.1.title.parent().unwrap_or(&copy.1.title));
                self.status = Some(match remember_data_folder(&mut self.settings, &copy.1) {
                    Ok(()) => Status::info(format!("Copied the CD to {folder}; reading from there now")),
                    Err(e) => Status::error(format!("Copied the CD to {folder}, but couldn't remember the folder: {e}")),
                });
                Some(*copy)
            }
            Copied::Cancelled => None,
            Copied::Failed(why) => {
                match &mut self.overlay {
                    Some(Overlay::DataFolder { message, .. }) => *message = Some(why),
                    _ => self.status = Some(Status::error(why)),
                }
                None
            }
        })
    }

    /// Keys in the found-data dialog: Enter or the keys that close a popup close it.
    pub(super) fn on_data_found_key(&mut self, k: &KeyEvent) {
        if k.code == KeyCode::Enter || closes(k) {
            self.overlay = None;
        }
    }

    /// The dialog shown once when the data was found by searching rather than chosen: why data
    /// found earlier (in the folder chosen before, say) wouldn't open, if any was, where this is,
    /// why ORC-TUI looked there, and that the folder is now remembered.
    pub(super) fn render_data_found(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(Overlay::DataFound { source, failed, not_remembered }) = &self.overlay else { return };
        // As in About: 2 border columns plus 2 columns of padding each side.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 66);
        let text_width = width - 6;
        // Paragraphs, each with a blank line after it but the first: the folder follows it at once.
        let failed = failed.iter().map(|why| (why.clone(), theme.popup.patch(theme.error), true));
        let paragraphs = failed.chain([
            ("ORC-TUI found the data files (OBJ.aaa and CNT.IDX) in".to_string(), theme.popup, false),
            (self.data_folder.clone(), theme.popup.patch(theme.header), true),
            (found_reason(source), theme.popup, true),
            match not_remembered {
                None => (
                    "It will use this folder from now on. To change it, open Options › Data folder.".into(),
                    theme.popup.patch(theme.footer),
                    true,
                ),
                Some(why) => (format!("It couldn't remember this folder for next time: {why}"), theme.popup.patch(theme.error), true),
            },
        ]);
        let mut lines: Vec<(String, Style)> = vec![(String::new(), theme.popup)];
        for (text, style, gap) in paragraphs {
            lines.extend(wrap_plain(&text, text_width).into_iter().map(|l| (l, style)));
            if gap {
                lines.push((String::new(), theme.popup));
            }
        }
        let inner = self.popup(f, area, "Data found", "Enter OK", width, lines.len() + 2);
        for (k, (text, style)) in lines.iter().take(usize::from(inner.height)).enumerate() {
            f.render_widget(Paragraph::new(format!("  {text}")).style(*style), row_rect(inner, k));
        }
    }

    /// Keys in the data-lost window: Enter, or any key that closes a popup, goes to the locate
    /// screen, as there's no data to go back to.
    pub(super) fn on_data_lost_key(&mut self, k: &KeyEvent) {
        if k.code == KeyCode::Enter || closes(k) {
            self.exit = Some(Exit::DataLost);
        }
    }

    /// Shown when OBJ.aaa can't be read in reduced memory mode: which file, why, and that the
    /// locate screen comes next.
    pub(super) fn render_data_lost(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(Overlay::DataLost { why }) = &self.overlay else { return };
        // As in the found-data dialog.
        let width = usize::from(area.width).saturating_sub(4).clamp(24, 66);
        let text_width = width - 6;
        let paragraphs = [
            ("ORC-TUI can no longer read the data file".to_string(), theme.popup, false),
            (self.title_path.clone(), theme.popup.patch(theme.header), true),
            (
                format!("It may be on a drive that was removed, or it may be missing or damaged ({why})."),
                theme.popup.patch(theme.error),
                true,
            ),
            ("Press Enter to choose where the data is.".to_string(), theme.popup.patch(theme.footer), true),
        ];
        let mut lines: Vec<(String, Style)> = vec![(String::new(), theme.popup)];
        for (text, style, gap) in paragraphs {
            lines.extend(wrap_plain(&text, text_width).into_iter().map(|l| (l, style)));
            if gap {
                lines.push((String::new(), theme.popup));
            }
        }
        let inner = self.popup(f, area, "Data file missing", "Enter find the data", width, lines.len() + 2);
        for (k, (text, style)) in lines.iter().take(usize::from(inner.height)).enumerate() {
            f.render_widget(Paragraph::new(format!("  {text}")).style(*style), row_rect(inner, k));
        }
    }

    pub(super) fn render_data_folder(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        let Some(Overlay::DataFolder { input, message, on_cd }) = &self.overlay else { return };
        let width = usize::from(area.width).saturating_sub(4).clamp(56, 80);
        let (hint, height) = if *on_cd { ("Enter open · Tab copy the CD · Esc cancel", 8) } else { ("Enter open · Esc cancel", 7) };
        let inner = self.popup(f, area, "Data folder", hint, width, height);
        input.render(f, row_rect(inner, 1), "  Folder: ", theme.popup.patch(theme.header), theme.popup, true);
        self.clicks.add(row_rect(inner, 1), Target::Text);
        if let Some(msg) = message {
            f.render_widget(Paragraph::new(format!("  {msg}")).style(theme.popup.patch(theme.error)), row_rect(inner, 2));
        }
        let help = "  The folder containing OBJ.aaa and CNT.IDX; ~ is your home folder.";
        f.render_widget(Paragraph::new(help).style(theme.popup.patch(theme.footer)), row_rect(inner, 4));
        if *on_cd {
            let copy = "  Tab copies the CD to this computer, so it isn't needed to read.";
            f.render_widget(Paragraph::new(copy).style(theme.popup.patch(theme.footer)), row_rect(inner, 5));
        }
    }
}

/// Whether `folder` is on one of the CDs in `discs`.
pub(super) fn on_disc(folder: &Path, discs: &[PathBuf]) -> bool {
    let full = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let folder = full(folder);
    discs.iter().any(|d| folder.starts_with(full(d)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;
    use crate::tui::test_support::browser;
    use crate::tui::widgets::TextInput;

    #[test]
    fn a_folder_without_data_says_so_until_the_next_key() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.overlay = Some(Overlay::DataFolder { input: TextInput::new("no-orc-data-here"), message: None, on_cd: false });
        b.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(b.exit.is_none());
        assert!(matches!(&b.overlay, Some(Overlay::DataFolder { message: Some(m), .. }) if m.starts_with("No OBJ.aaa")));
        b.on_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(matches!(&b.overlay, Some(Overlay::DataFolder { input, message: None, .. }) if input.text == "no-orc-data-herex"));
    }

    #[test]
    fn tab_in_the_data_folder_prompt_copies_the_cd_only_when_reading_from_one() {
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
        b.overlay = Some(Overlay::DataFolder { input: TextInput::new("x"), message: None, on_cd: false });
        b.on_key(tab);
        assert!(b.exit.is_none());
        b.overlay = Some(Overlay::DataFolder { input: TextInput::new("x"), message: None, on_cd: true });
        b.on_key(tab);
        assert!(matches!(b.exit, Some(Exit::CopyCd)));
    }

    #[test]
    fn the_found_data_dialog_says_where_and_why_and_closes_on_enter() {
        use crate::orc::{Setup, Source};
        use ratatui::{backend::TestBackend, Terminal};
        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        let wine = Setup::Wine(PathBuf::from("/opt/wine-orc"));
        b.overlay = Some(Overlay::DataFound { source: Source::Installed(wine), failed: None, not_remembered: None });
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| b.render(f)).unwrap();
        // The popup's lines, inside its borders, joined up again where they were wrapped.
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> =
            (0..24).map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>().replace('│', " ").trim().to_string()).collect();
        let text = rows.join(" ");
        assert!(text.contains("Data found") && text.contains("found the data files"));
        assert!(text.contains("installed the original viewer there, according to Wine's registry in /opt/wine-orc."));
        assert!(text.contains("Options › Data folder"));
        // The smallest window, and smaller, don't break it.
        for (w, h) in [(75, 24), (74, 24), (75, 23), (1, 1)] {
            Terminal::new(TestBackend::new(w, h)).unwrap().draw(|f| b.render(f)).unwrap();
        }
        // Arrows don't close it; Enter does.
        b.on_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert!(matches!(b.overlay, Some(Overlay::DataFound { .. })));
        b.on_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(b.overlay.is_none());
        // When the folder couldn't be remembered, it says so instead.
        b.overlay = Some(Overlay::DataFound {
            source: Source::CurrentFolder,
            failed: None,
            not_remembered: Some("Permission denied (os error 13)".into()),
        });
        terminal.draw(|f| b.render(f)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = (0..24)
            .map(|y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>().replace('│', " ").trim().to_string() + " ")
            .collect();
        assert!(text.contains("couldn't remember this folder for next time: Permission denied") && !text.contains("from now on"));
    }

    #[test]
    fn found_reasons_name_the_windows_they_came_from() {
        use crate::orc::{Setup, Source};
        assert_eq!(found_reason(&Source::CurrentFolder), "It's the folder ORC-TUI was started from.");
        assert_eq!(found_reason(&Source::DefaultInstall(Setup::Windows)), "It's where the CD's setup installs the original viewer.");
        assert_eq!(
            found_reason(&Source::SetupRunFrom(Setup::CrossOver("ORC".into()))),
            "The CD's setup was run from there, according to the registry of CrossOver bottle \"ORC\"."
        );
        assert_eq!(
            found_reason(&Source::Installed(Setup::Windows)),
            "The CD's setup installed the original viewer there, according to the Windows registry."
        );
    }

    #[test]
    fn searches_each_folder_once() {
        // The saved folder is also the current one, as when it was found there last time.
        let cwd = std::env::current_dir().unwrap();
        let mut settings = Settings::default();
        settings.set_data_folder(&cwd.to_string_lossy());
        let folders: Vec<_> = data_search_folders(&settings).collect();
        // The saved folder comes first, with no source: it was chosen, not found.
        assert_eq!(folders[0], (cwd.clone(), None));
        assert_eq!(folders.iter().filter(|(f, _)| *f == cwd).count(), 1);
        // One typed into settings.toml by hand may start with ~.
        settings.set_data_folder("~/ORC");
        assert_eq!(data_search_folders(&settings).next(), Some((expand_home("~/ORC"), None)));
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
