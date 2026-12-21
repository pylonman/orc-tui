//! Finding the ORC data: the folders searched, the locate-your-data screen (a CD or a folder) and
//! the Data folder prompt.

use crate::orc::{self, Setup, Source, Title, TitleLocation};
use crate::settings::Settings;
use ratatui::{DefaultTerminal, Frame};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::cell::Cell;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use super::{APP_NAME, Browser, Exit, Overlay, Status};
use super::input::closes;
use super::copy_screen::{copy_screen, Copied};
use super::mouse::Target;
use super::options::{options_menu, Opt, Prefs};
use super::theme::Theme;
use super::widgets::{ctrl, display_path, draw_frame, draw_title_bar, row_rect, too_small, types_char, wrap_plain, TextInput, TitleBar};

/// Width of the explanatory text on the locate-your-data screen.
const MAX_PROSE_WIDTH: usize = 76;

/// A path typed by the user, with a leading "~" meaning the home folder.
fn expand_home(input: &str) -> PathBuf {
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
fn open_data(input: &str, reduced: bool) -> Result<(Title, TitleLocation), String> {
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

/// How often the locate screen looks for a CD put in a drive, and for the folder chosen last time
/// (which may be on a CD).
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// Whether `folder` is on one of the CDs in `discs`.
pub(super) fn on_disc(folder: &Path, discs: &[PathBuf]) -> bool {
    let full = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let folder = full(folder);
    discs.iter().any(|d| folder.starts_with(full(d)))
}

/// Shown when Linux can't read CDs until the computer is restarted.
const RESTART_FOR_CDS: &str = "Linux can't read CDs until the computer is restarted: its kernel was updated since the computer started, so the CD drive's driver can't be loaded.";

/// The choices on the locate screen.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Cd,
    Copy,
    Folder,
}

/// The choices, top to bottom.
const CHOICES: [Choice; 3] = [Choice::Cd, Choice::Copy, Choice::Folder];

/// What a key or click on the locate screen asks for.
#[derive(PartialEq, Debug)]
enum Action {
    Open(String),
    /// Copy the CD in this folder to this computer, and read the copy.
    Copy(PathBuf),
    /// Mount the disc in this drive, then read it, or copy it.
    Mount {
        device: String,
        then_copy: bool,
    },
    Quit,
    None,
}

/// The locate-your-data screen.
struct LocateScreen {
    choice: Choice,
    input: TextInput,
    /// Whether the folder has been typed in, so a CD put in later doesn't take the choice away.
    typed: bool,
    /// Why the last choice didn't open; cleared by the next key.
    message: Option<String>,
    /// Whether the data was found at startup but wouldn't open, rather than not found.
    wont_open: bool,
    /// The place being opened, shown while it opens: a CD can take seconds to start up.
    opening: Option<String>,
    /// The CD with the data, if one is in a drive.
    cd: Option<PathBuf>,
    /// Discs in the drives without the data, to say why they aren't offered.
    other_discs: Vec<PathBuf>,
    /// Linux: drives with a disc that isn't mounted yet (see `orc::unmounted_discs`).
    unmounted: Vec<String>,
    /// Linux can't read CDs until the computer is restarted (see `orc::cds_need_restart`).
    restart_for_cds: bool,
    /// The folders searched at startup, as shown.
    searched: Vec<String>,
    /// The choices' rows on screen, for clicks; set while drawing.
    rows: Cell<[Option<Rect>; 3]>,
    /// The choice a left button press was on, so letting go there clicks it.
    pressed: Option<Choice>,
}

impl LocateScreen {
    /// `failed` is why data found at startup wouldn't open, if any was.
    fn new(settings: &Settings, failed: Option<String>) -> LocateScreen {
        let mut screen = LocateScreen {
            choice: Choice::Folder,
            input: TextInput::new(settings.data_folder().unwrap_or_default()),
            typed: false,
            wont_open: failed.is_some(),
            message: failed,
            opening: None,
            cd: None,
            other_discs: Vec::new(),
            unmounted: Vec::new(),
            restart_for_cds: orc::cds_need_restart(),
            searched: data_search_folders(settings).map(|(p, _)| display_path(&p)).collect(),
            rows: Cell::new([None; 3]),
            pressed: None,
        };
        screen.found_discs(orc::disc_folders(), orc::unmounted_discs());
        screen
    }

    /// Takes in the discs now in the drives, mounted and not. Returns whether the screen changes.
    fn found_discs(&mut self, discs: Vec<PathBuf>, unmounted: Vec<String>) -> bool {
        let (with_data, without): (Vec<PathBuf>, Vec<PathBuf>) = discs.into_iter().partition(|d| orc::locate_title(d).is_some());
        let cd = with_data.into_iter().next();
        if cd == self.cd && without == self.other_discs && unmounted == self.unmounted {
            return false;
        }
        // Something to read from the CD row: a CD with the data, or a disc to mount and look at.
        let offer = |cd: &Option<PathBuf>, unmounted: &[String]| cd.is_some() || !unmounted.is_empty();
        // A CD just put in becomes the choice, unless a folder has been typed.
        if offer(&cd, &unmounted) && !offer(&self.cd, &self.unmounted) && !self.typed {
            self.choice = Choice::Cd;
        }
        if !offer(&cd, &unmounted) {
            self.choice = Choice::Folder;
        }
        (self.cd, self.other_discs, self.unmounted) = (cd, without, unmounted);
        true
    }

    fn on_key(&mut self, k: KeyEvent) -> Action {
        self.message = None;
        let ctrl_c = matches!(k.code, KeyCode::Char('c' | 'C')) && ctrl(&k);
        match k.code {
            KeyCode::Esc => return Action::Quit,
            _ if ctrl_c => return Action::Quit,
            KeyCode::Up | KeyCode::BackTab | KeyCode::Down | KeyCode::Tab => {
                let at = CHOICES.iter().position(|&c| c == self.choice).unwrap_or(0);
                let up = matches!(k.code, KeyCode::Up | KeyCode::BackTab);
                self.choice = CHOICES[if up { at.saturating_sub(1) } else { (at + 1).min(CHOICES.len() - 1) }];
            }
            KeyCode::Enter => return self.activate(),
            // Typing while a CD choice is chosen types the folder; other editing keys do nothing.
            _ if self.choice != Choice::Folder && !(matches!(k.code, KeyCode::Char(_)) && types_char(&k)) => {}
            _ => {
                self.choice = Choice::Folder;
                self.typed |= self.input.edit(&k);
            }
        }
        Action::None
    }

    /// Opens the chosen place.
    fn activate(&mut self) -> Action {
        match (self.choice, &self.cd) {
            (Choice::Cd, Some(cd)) => Action::Open(cd.to_string_lossy().into_owned()),
            (Choice::Copy, Some(cd)) => Action::Copy(cd.clone()),
            (Choice::Cd | Choice::Copy, None) if !self.unmounted.is_empty() => {
                Action::Mount { device: self.unmounted[0].clone(), then_copy: self.choice == Choice::Copy }
            }
            (Choice::Cd | Choice::Copy, None) => {
                self.message = Some(if self.restart_for_cds {
                    "Restart the computer to read CDs (see above), or enter a folder below.".into()
                } else {
                    "No CD with the data found yet. Put it in a drive, or enter a folder below.".into()
                });
                Action::None
            }
            (Choice::Folder, _) => Action::Open(self.input.text.clone()),
        }
    }

    /// A left click chooses a row and lets go of it on the same row; a click on the chosen row opens
    /// it, and a click in the folder box also moves its cursor.
    fn on_mouse(&mut self, m: MouseEvent) -> Action {
        let at = |rows: [Option<Rect>; 3]| {
            let pos = Position::new(m.column, m.row);
            CHOICES.into_iter().zip(rows).find(|(_, r)| r.is_some_and(|r| r.contains(pos))).map(|(c, _)| c)
        };
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.pressed = at(self.rows.get()),
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed = self.pressed.take();
                let Some(choice) = at(self.rows.get()).filter(|&c| Some(c) == pressed) else { return Action::None };
                self.message = None;
                match choice {
                    Choice::Folder => {
                        self.choice = Choice::Folder;
                        self.input.click(m.column);
                    }
                    // Without a CD, there's nothing to choose, so say so at once.
                    cd_choice if self.choice == cd_choice || (self.cd.is_none() && self.unmounted.is_empty()) => {
                        self.choice = cd_choice;
                        return self.activate();
                    }
                    cd_choice => self.choice = cd_choice,
                }
            }
            _ => {}
        }
        Action::None
    }

    fn render(&self, f: &mut Frame, theme: &Theme) {
        if too_small(f, theme.base) {
            return;
        }
        let (header, body, footer) = draw_frame(f, theme);
        draw_title_bar(f.buffer_mut(), header, header, &TitleBar::centred(&format!("{APP_NAME} · Locate your ORC data")), theme);
        f.render_widget(Paragraph::new(" ↑↓ choose  Enter open  Esc quit").style(theme.footer), footer);

        let width = usize::from(body.width).saturating_sub(4).min(MAX_PROSE_WIDTH);
        let column = Rect::new(body.x + 2, body.y + 1, width as u16, body.height.saturating_sub(1));
        let mut rows: Vec<(String, Style)> = Vec::new();
        let mut para = |text: &str, style: Style| {
            rows.extend(wrap_plain(text, width).into_iter().map(|l| (l, style)));
            rows.push((String::new(), style));
        };
        match &self.cd {
            Some(cd) => para(&format!("Found the Objectivism Research CD-ROM in {}.", display_path(cd)), Style::default()),
            None => {
                let problem = if self.wont_open { "the ones it found couldn't be opened" } else { "couldn't find them on this computer" };
                para(
                    &format!("ORC-TUI reads the data files (OBJ.aaa and CNT.IDX) from your own copy of the Objectivism Research CD-ROM, but {problem}."),
                    Style::default(),
                );
            }
        }
        para(
            "Read them from the CD, copy them to this computer so the CD isn't needed, or enter the folder they were copied to. ORC-TUI remembers your choice for next time.",
            Style::default(),
        );
        if self.restart_for_cds && self.cd.is_none() {
            para(RESTART_FOR_CDS, theme.error);
        }
        let first_choice = rows.len();
        rows.extend(std::iter::repeat_n((String::new(), Style::default()), CHOICES.len()));
        rows.push((String::new(), Style::default()));
        // Wrapped, as an error names a folder, which may be long.
        let (note, style) = match (&self.opening, &self.message) {
            (Some(place), _) => (format!("Opening {place}…"), theme.footer),
            (None, Some(message)) => (message.clone(), theme.error),
            (None, None) => (String::new(), theme.error),
        };
        rows.extend(wrap_plain(&note, width).into_iter().map(|l| (l, style)));
        rows.push((String::new(), Style::default()));
        rows.push(("Looked in:".into(), theme.footer));
        rows.extend(self.searched.iter().map(|p| (format!("  {p}"), theme.footer)));
        for (i, (text, style)) in rows.iter().enumerate().take(usize::from(column.height)) {
            if !(first_choice..first_choice + CHOICES.len()).contains(&i) {
                f.render_widget(Paragraph::new(text.as_str()).style(*style), row_rect(column, i));
            }
        }

        let row = |i: usize| (first_choice + i < usize::from(column.height)).then(|| row_rect(column, first_choice + i));
        let (cd_row, copy_row, folder_row) = (row(0), row(1), row(2));
        self.rows.set([cd_row, copy_row, folder_row]);
        let label = |choice: Choice, text: &str| {
            let chosen = self.choice == choice;
            Span::styled(format!("{} {text}", if chosen { '▸' } else { ' ' }), if chosen { theme.selected } else { theme.header })
        };
        if let Some(area) = cd_row {
            let detail = match (&self.cd, self.other_discs.first()) {
                (Some(cd), _) => Span::raw(format!(" in {}", display_path(cd))),
                // Enter opens it, whatever other discs there are (see `activate`).
                (None, _) if !self.unmounted.is_empty() => Span::styled("  A disc is in the drive: Enter opens it", theme.footer),
                (None, Some(other)) => Span::styled(format!("  The disc in {} isn't the ORC CD", display_path(other)), theme.footer),
                (None, None) if self.restart_for_cds => Span::styled("  Restart the computer first", theme.footer),
                (None, None) => Span::styled("  Insert the CD; ORC-TUI is watching for it", theme.footer),
            };
            let line = Line::from(vec![label(Choice::Cd, "Read from the CD"), detail]);
            f.render_widget(Paragraph::new(line), area);
        }
        if let Some(area) = copy_row {
            let detail = if self.cd.is_some() { "  and read it from there, without the CD" } else { "" };
            let line = Line::from(vec![label(Choice::Copy, "Copy the CD to this computer"), Span::styled(detail, theme.footer)]);
            f.render_widget(Paragraph::new(line), area);
        }
        if let Some(area) = folder_row {
            let label = label(Choice::Folder, "Folder:");
            let label_width = label.width() as u16 + 1;
            f.render_widget(Paragraph::new(Line::from(label)), area);
            let focused = self.choice == Choice::Folder;
            let input_area = Rect { x: area.x + label_width, width: area.width.saturating_sub(label_width), ..area };
            self.input.render(f, input_area, "", Style::default(), Style::default(), focused);
        }
    }
}

/// Opens the data in `folder` (in reduced memory mode if `reduced`), saying so on `screen` first:
/// reading a CD that has just been put in can take a few seconds.
fn open_showing(
    terminal: &mut DefaultTerminal,
    screen: &mut LocateScreen,
    theme: &Theme,
    folder: &str,
    reduced: bool,
) -> io::Result<Result<(Title, TitleLocation), String>> {
    screen.opening = Some(display_path(&expand_home(folder)));
    terminal.draw(|f| screen.render(f, theme))?;
    screen.opening = None;
    Ok(open_data(folder, reduced))
}

/// Copies the CD in `cd` to this computer on the copy screen and returns the copy, opened (in
/// reduced memory mode if `reduced`); or, if it's cancelled or fails, nothing (saying why on
/// `screen`).
fn copy_cd(
    terminal: &mut DefaultTerminal,
    theme: &Theme,
    screen: &mut LocateScreen,
    cd: &Path,
    reduced: bool,
) -> io::Result<Option<(Title, TitleLocation)>> {
    let Some(from) = orc::locate_title(cd) else {
        screen.message = Some(format!("No OBJ.aaa / CNT.IDX found in {} any more", display_path(cd)));
        return Ok(None);
    };
    Ok(match copy_screen(terminal, theme, &from, reduced)? {
        Copied::Done(data) => Some(*data),
        Copied::Cancelled => None,
        Copied::Failed(why) => {
            screen.message = Some(why);
            None
        }
    })
}

/// The folder chosen last time, watched so it's opened when it turns up (a CD put back in), but
/// not tried again and again if it's there but won't open.
struct SavedFolder {
    folder: Option<String>,
    /// Whether it had the data at the last look.
    there: bool,
}

impl SavedFolder {
    fn new(folder: Option<String>) -> SavedFolder {
        let mut saved = SavedFolder { folder, there: false };
        saved.look();
        saved
    }

    /// Looks for the data again: whether it has turned up since the last look.
    fn look(&mut self) -> bool {
        let there = self.folder.as_deref().is_some_and(|f| orc::locate_title(&expand_home(f)).is_some());
        let was_there = std::mem::replace(&mut self.there, there);
        there && !was_there
    }
}

/// Shown when the data can't be found: offers a CD with the data, if one is in a drive, and asks
/// for a folder, until one opens (for the caller to remember) or the user quits. Every few seconds
/// it looks again for a CD, and opens the folder chosen last time if it has turned up (a CD put
/// back in) and nothing has been typed meanwhile. `failed` is why data found at startup wouldn't
/// open, if any was.
pub(super) fn locate_screen(
    terminal: &mut DefaultTerminal,
    settings: &Settings,
    failed: Option<String>,
) -> io::Result<Option<(Title, TitleLocation)>> {
    let prefs = Prefs::load(settings);
    let theme = prefs.current_theme();
    let reduced = prefs.reduced_memory;
    let mut screen = LocateScreen::new(settings, failed);
    let mut saved = SavedFolder::new(settings.data_folder().map(str::to_owned));
    let mut redraw = true;
    let mut next_check = Instant::now() + CHECK_EVERY;
    loop {
        if Instant::now() >= next_check {
            // Not while a folder is being typed, which would be cut off.
            if saved.look() && !screen.typed {
                let folder = saved.folder.clone().unwrap_or_default();
                match open_showing(terminal, &mut screen, theme, &folder, reduced)? {
                    Ok(data) => return Ok(Some(data)),
                    Err(msg) => screen.message = Some(msg),
                }
                redraw = true;
            }
            redraw |= screen.found_discs(orc::disc_folders(), orc::unmounted_discs());
            next_check = Instant::now() + CHECK_EVERY;
        }
        if std::mem::take(&mut redraw) {
            terminal.draw(|f| screen.render(f, theme))?;
        }
        if !event::poll(next_check.saturating_duration_since(Instant::now()))? {
            continue;
        }
        // Mouse capture is on, so mouse movement is reported constantly; it, key releases (which
        // Windows reports) and the rest are skipped without drawing again.
        let action = match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => screen.on_key(k),
            Event::Mouse(m) if matches!(m.kind, MouseEventKind::Down(_) | MouseEventKind::Up(_)) => screen.on_mouse(m),
            Event::Resize(..) => Action::None,
            _ => continue,
        };
        redraw = true;
        match action {
            Action::Quit => return Ok(None),
            Action::Open(folder) => match open_showing(terminal, &mut screen, theme, &folder, reduced)? {
                Ok(data) => return Ok(Some(data)),
                Err(msg) => screen.message = Some(msg),
            },
            Action::Copy(cd) => {
                if let Some(data) = copy_cd(terminal, theme, &mut screen, &cd, reduced)? {
                    return Ok(Some(data));
                }
            }
            Action::Mount { device, then_copy } => {
                screen.opening = Some(format!("the disc in {device}"));
                terminal.draw(|f| screen.render(f, theme))?;
                screen.opening = None;
                if let Err(why) = orc::mount_disc(&device) {
                    screen.message =
                        Some(format!("Couldn't open the disc: {why}. Open it in your file manager, and ORC-TUI will find it."));
                    continue;
                }
                screen.found_discs(orc::disc_folders(), orc::unmounted_discs());
                // The disc may be the folder chosen last time: it's read or copied as asked here,
                // not opened again by the next look (after a copy is cancelled, say).
                saved.look();
                // Mounted: read or copy it straight away if it's the ORC CD; if not, the CD row says so.
                if let Some(cd) = screen.cd.clone() {
                    if then_copy {
                        if let Some(data) = copy_cd(terminal, theme, &mut screen, &cd, reduced)? {
                            return Ok(Some(data));
                        }
                        continue;
                    }
                    match open_showing(terminal, &mut screen, theme, &cd.to_string_lossy(), reduced)? {
                        Ok(data) => return Ok(Some(data)),
                        Err(msg) => screen.message = Some(msg),
                    }
                }
            }
            Action::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;
    use crate::tui::test_support::browser;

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

    /// Data that's there but won't open isn't just skipped: the search says why, and so do the
    /// locate screen and, when it's found elsewhere, the found-data window.
    #[test]
    fn data_that_wont_open_says_why() {
        use ratatui::{backend::TestBackend, Terminal};
        let shown = |t: &Terminal<TestBackend>| -> String {
            let buffer = t.backend().buffer();
            let rows = (0..30).map(|y| (0..100).map(|x| buffer[(x, y)].symbol()).collect::<String>());
            rows.map(|r| r.replace('│', " ").trim().to_string() + " ").collect()
        };
        let (bad, other) = (FakeCd::new("wont-open"), FakeCd::new("wont-open-either"));
        let folders = [PathBuf::from("no-orc-data-here"), bad.0.clone(), other.0.clone()];
        let search = search_for_data(folders.into_iter().map(|f| (f, None)), false);
        assert!(search.found.is_none());
        let why = search.failed.expect("a reason");
        assert!(why.starts_with(&format!("Couldn't read {}: ", display_path(&bad.0.join("OBJ.aaa")))), "{why}");

        let theme = Prefs::load(&Settings::default());
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        let mut screen = LocateScreen::new(&Settings::default(), Some(why));
        screen.found_discs(Vec::new(), Vec::new());
        terminal.draw(|f| screen.render(f, theme.current_theme())).unwrap();
        let text = shown(&terminal);
        assert!(text.contains("the ones it found couldn't be opened") && text.contains("Couldn't read "), "{text}");
        assert!(!text.contains("couldn't find them"), "{text}");

        let title = Title::empty();
        let mut b = browser(&title, Vec::new());
        b.overlay = Some(Overlay::DataFound {
            source: Source::CurrentFolder,
            failed: Some("Couldn't read /old/OBJ.aaa: it's damaged".into()),
            not_remembered: None,
        });
        terminal.draw(|f| b.render(f)).unwrap();
        let text = shown(&terminal);
        assert!(text.contains("Couldn't read /old/OBJ.aaa: it's damaged") && text.contains("found the data files"), "{text}");
    }

    /// A folder holding (empty) OBJ.aaa and CNT.IDX, standing for a CD; removed when dropped.
    struct FakeCd(PathBuf);

    impl FakeCd {
        fn new(name: &str) -> FakeCd {
            let dir = std::env::temp_dir().join(format!("orc-tui-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            for file in ["OBJ.aaa", "CNT.IDX"] {
                std::fs::write(dir.join(file), "").unwrap();
            }
            FakeCd(dir)
        }
    }

    impl Drop for FakeCd {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn press(screen: &mut LocateScreen, code: KeyCode) -> Action {
        screen.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Ctrl+C quits in either case (Caps Lock), but not AltGr+C, which Windows reports as Ctrl+Alt+C.
    #[test]
    fn ctrl_c_quits_but_altgr_c_doesnt() {
        let mut screen = LocateScreen::new(&Settings::default(), None);
        let key = |c, modifiers| KeyEvent::new(KeyCode::Char(c), modifiers);
        assert_eq!(screen.on_key(key('c', KeyModifiers::CONTROL)), Action::Quit);
        assert_eq!(screen.on_key(key('C', KeyModifiers::CONTROL | KeyModifiers::SHIFT)), Action::Quit);
        assert_ne!(screen.on_key(key('c', KeyModifiers::CONTROL | KeyModifiers::ALT)), Action::Quit);
    }

    #[test]
    fn without_a_cd_the_cd_choice_says_to_insert_it_and_typing_types_the_folder() {
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(Vec::new(), Vec::new());
        screen.restart_for_cds = false;
        assert_eq!(screen.choice, Choice::Folder);
        // Up goes through the copy choice to the CD, and stops there.
        assert_eq!(press(&mut screen, KeyCode::Up), Action::None);
        assert_eq!(screen.choice, Choice::Copy);
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::None);
        assert!(screen.message.as_deref().is_some_and(|m| m.starts_with("No CD")));
        press(&mut screen, KeyCode::Up);
        press(&mut screen, KeyCode::Up);
        assert_eq!(screen.choice, Choice::Cd);
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::None);
        assert!(screen.message.as_deref().is_some_and(|m| m.starts_with("No CD")));
        // Left on the CD row doesn't move the folder's cursor; a letter goes to the folder.
        press(&mut screen, KeyCode::Left);
        assert_eq!(screen.choice, Choice::Cd);
        press(&mut screen, KeyCode::Char('x'));
        assert_eq!((screen.choice, screen.input.text.as_str(), screen.message.is_none()), (Choice::Folder, "x", true));
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Open("x".into()));
        assert_eq!(press(&mut screen, KeyCode::Esc), Action::Quit);
    }

    #[test]
    fn a_cd_put_in_becomes_the_choice_unless_a_folder_was_typed() {
        let cd = FakeCd::new("locate-cd");
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(Vec::new(), Vec::new());
        assert!(screen.found_discs(vec![cd.0.clone()], Vec::new()));
        assert!(!screen.found_discs(vec![cd.0.clone()], Vec::new()), "nothing changed");
        assert_eq!(screen.choice, Choice::Cd);
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Open(cd.0.to_string_lossy().into_owned()));
        // Taken out again: back to the folder.
        assert!(screen.found_discs(Vec::new(), Vec::new()));
        assert_eq!(screen.choice, Choice::Folder);

        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(Vec::new(), Vec::new());
        press(&mut screen, KeyCode::Char('/'));
        screen.found_discs(vec![cd.0.clone()], Vec::new());
        assert_eq!(screen.choice, Choice::Folder);
        // A disc without the data isn't offered.
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(vec![std::env::temp_dir()], Vec::new());
        assert_eq!((screen.cd.as_ref(), screen.other_discs.len()), (None, 1));
    }

    #[test]
    fn a_disc_not_yet_opened_is_offered_and_enter_opens_it() {
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(Vec::new(), Vec::new());
        assert!(screen.found_discs(Vec::new(), vec!["/dev/sr0".into()]));
        assert_eq!(screen.choice, Choice::Cd);
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Mount { device: "/dev/sr0".into(), then_copy: false });
        press(&mut screen, KeyCode::Down);
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Mount { device: "/dev/sr0".into(), then_copy: true });
        press(&mut screen, KeyCode::Up);
        // Once mounted, and it's the ORC CD, it's offered as usual and stays the choice.
        let cd = FakeCd::new("locate-mounted");
        assert!(screen.found_discs(vec![cd.0.clone()], Vec::new()));
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Open(cd.0.to_string_lossy().into_owned()));
    }

    #[test]
    fn a_disc_not_yet_opened_is_offered_beside_another_disc() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(vec![std::env::temp_dir()], vec!["/dev/sr0".into()]);
        screen.restart_for_cds = false;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| screen.render(f, Prefs::load(&Settings::default()).current_theme())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Read from the CD  A disc is in the drive: Enter opens it"));
        assert_eq!(press(&mut screen, KeyCode::Enter), Action::Mount { device: "/dev/sr0".into(), then_copy: false });
    }

    #[test]
    fn clicks_choose_a_row_and_a_second_click_opens_it() {
        use ratatui::{backend::TestBackend, Terminal};
        let cd = FakeCd::new("locate-click");
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(vec![cd.0.clone()], Vec::new());
        screen.restart_for_cds = false;
        let mut terminal = Terminal::new(TestBackend::new(80, 30)).unwrap();
        terminal.draw(|f| screen.render(f, Prefs::load(&Settings::default()).current_theme())).unwrap();
        let [Some(cd_row), Some(copy_row), Some(folder_row)] = screen.rows.get() else { panic!("all rows drawn") };
        let click = |screen: &mut LocateScreen, row: Rect, column: u16| {
            let at = |kind| MouseEvent { kind, column, row: row.y, modifiers: KeyModifiers::NONE };
            screen.on_mouse(at(MouseEventKind::Down(MouseButton::Left)));
            screen.on_mouse(at(MouseEventKind::Up(MouseButton::Left)))
        };
        assert_eq!(click(&mut screen, folder_row, folder_row.x + 1), Action::None);
        assert_eq!(screen.choice, Choice::Folder);
        assert_eq!(click(&mut screen, cd_row, cd_row.x + 1), Action::None);
        assert_eq!(screen.choice, Choice::Cd);
        assert_eq!(click(&mut screen, cd_row, cd_row.x + 1), Action::Open(cd.0.to_string_lossy().into_owned()));
        assert_eq!(click(&mut screen, copy_row, copy_row.x + 1), Action::None);
        assert_eq!(click(&mut screen, copy_row, copy_row.x + 1), Action::Copy(cd.0.clone()));
        screen.choice = Choice::Cd;
        // Without a CD, a click on its row says so.
        screen.found_discs(Vec::new(), Vec::new());
        assert_eq!(click(&mut screen, cd_row, cd_row.x + 1), Action::None);
        assert!(screen.message.as_deref().is_some_and(|m| m.starts_with("No CD")));
        screen.found_discs(vec![cd.0.clone()], Vec::new());
        // Pressed on one row and let go on the other: nothing.
        let at = |kind, row: Rect| MouseEvent { kind, column: row.x + 1, row: row.y, modifiers: KeyModifiers::NONE };
        screen.on_mouse(at(MouseEventKind::Down(MouseButton::Left), folder_row));
        assert_eq!(screen.on_mouse(at(MouseEventKind::Up(MouseButton::Left), cd_row)), Action::None);
        assert_eq!(screen.choice, Choice::Cd);
    }

    #[test]
    fn says_to_restart_when_linux_cant_read_cds() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.found_discs(Vec::new(), Vec::new());
        screen.restart_for_cds = true;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| screen.render(f, Prefs::load(&Settings::default()).current_theme())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Linux can't read CDs until the computer is restarted"));
        assert!(text.contains("Read from the CD  Restart the computer first"));
        press(&mut screen, KeyCode::Up);
        press(&mut screen, KeyCode::Enter);
        assert!(screen.message.as_deref().is_some_and(|m| m.starts_with("Restart the computer")));
    }

    #[test]
    fn says_what_it_is_opening_while_it_opens() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut screen = LocateScreen::new(&Settings::default(), None);
        screen.message = Some("an earlier error".into());
        screen.opening = Some("/run/media/alice/OBJROM107".into());
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| screen.render(f, Prefs::load(&Settings::default()).current_theme())).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Opening /run/media/alice/OBJROM107…") && !text.contains("an earlier error"));
    }

    #[test]
    fn draws_in_any_window_size() {
        use ratatui::{backend::TestBackend, Terminal};
        let cd = FakeCd::new("locate-sizes");
        for with_cd in [false, true] {
            let mut screen = LocateScreen::new(&Settings::default(), None);
            screen.found_discs(if with_cd { vec![cd.0.clone()] } else { Vec::new() }, Vec::new());
            screen.message = Some("No OBJ.aaa / CNT.IDX found in a very long folder name indeed".into());
            screen.restart_for_cds = true;
            for (w, h) in [(1, 1), (74, 24), (75, 23), (75, 24), (80, 24), (200, 60)] {
                let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
                terminal.draw(|f| screen.render(f, Prefs::load(&Settings::default()).current_theme())).unwrap();
            }
        }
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

    /// The folder chosen last time counts as turning up once, when the data appears in it, and
    /// not at all if it appears before a look that isn't acted on (a disc mounted by the screen).
    #[test]
    fn the_saved_folder_turns_up_once() {
        let cd = std::env::temp_dir().join(format!("orc-tui-saved-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cd);
        let mut saved = SavedFolder::new(Some(cd.to_string_lossy().into_owned()));
        assert!(!saved.look());
        std::fs::create_dir_all(&cd).expect("folder");
        std::fs::write(cd.join("OBJ.aaa"), "").expect("OBJ.aaa");
        std::fs::write(cd.join("CNT.IDX"), "").expect("CNT.IDX");
        assert!(saved.look(), "turned up");
        assert!(!saved.look(), "once");
        // Already there at the start: not opened by a look.
        assert!(!SavedFolder::new(saved.folder.clone()).look());
        // Gone (the disc taken out) and back, but looked at in between, as after a mount.
        std::fs::remove_file(cd.join("OBJ.aaa")).expect("remove");
        assert!(!saved.look());
        std::fs::write(cd.join("OBJ.aaa"), "").expect("OBJ.aaa");
        assert!(saved.look());
        let _ = std::fs::remove_dir_all(&cd);
        assert!(!SavedFolder::new(None).look());
    }
}
