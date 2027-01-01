//! The locate-your-data screen, shown when the ORC data can't be found: reads or copies a CD, or asks for
//! a folder.

use crate::orc::{self, Title, TitleLocation};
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
use super::APP_NAME;
use super::copy_screen::{copy_screen, Copied};
use super::locate::{data_search_folders, expand_home, open_data};
use super::options::Prefs;
use super::theme::Theme;
use super::widgets::{ctrl, display_path, draw_frame, draw_title_bar, row_rect, too_small, types_char, wrap_plain, TextInput, TitleBar};

/// Width of the explanatory text on the locate-your-data screen.
const MAX_PROSE_WIDTH: usize = 76;

/// How often the locate screen looks for a CD put in a drive, and for the folder chosen last time
/// (which may be on a CD).
const CHECK_EVERY: Duration = Duration::from_secs(2);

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
    use crate::orc::Source;
    use crate::tui::Overlay;
    use crate::tui::locate::search_for_data;
    use crate::tui::test_support::browser;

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
