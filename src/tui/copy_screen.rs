//! The copy-the-CD screen: says where the CD's data files will go and what the CD's license allows,
//! then copies them on Enter with a progress bar, which Esc cancels.

use crate::copy::{self, Progress};
use crate::orc::{self, Title, TitleLocation};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::widgets::Paragraph;
use ratatui::{DefaultTerminal, Frame};
use std::cell::Cell;
use std::io;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use super::shutdown;
use super::theme::Theme;
use super::widgets::{ctrl, display_path, draw_frame, draw_title_bar, row_rect, too_small, wrap_plain, TitleBar};
use super::APP_NAME;

/// Width of the text on the screen.
const MAX_PROSE_WIDTH: usize = 76;

/// Width of the progress bar.
const BAR_WIDTH: usize = 40;

/// The CD's license on what its buyer may do with it, quoted on the screen (from its license.rtf).
const LICENSE: &str = "You are licensed only to use this CDROM for your own personal research and enjoyment.";

/// How the copy ended.
pub(super) enum Copied {
    /// Copied and opened: read from here now.
    Done(Box<(Title, TitleLocation)>),
    /// Not copied: the user went back, or cancelled the copy (which deletes what was copied).
    Cancelled,
    /// Why it couldn't be copied.
    Failed(String),
}

/// A size in bytes, as people read it: MB below a gigabyte, else GB.
pub(super) fn size(bytes: u64) -> String {
    if bytes < 1_000_000_000 {
        format!("{} MB", (bytes + 500_000) / 1_000_000)
    } else {
        format!("{:.1} GB", bytes as f64 / 1e9)
    }
}

/// How far back the copy's speed is measured for the time left: a CD starts slowly while it spins
/// up, and reads faster towards the outside of the disc, so the speed since the start misleads.
const RATE_WINDOW: Duration = Duration::from_secs(10);

/// How often the progress is checked and drawn while copying.
const TICK: Duration = Duration::from_millis(200);

/// Roughly how long until the `remaining` bytes are copied at the speed over `recent` progress
/// (when, and bytes copied by then, oldest first), once there's enough of it to tell.
fn time_left(remaining: u64, recent: &VecDeque<(Instant, u64)>) -> Option<String> {
    let (&(start, copied_then), &(end, copied_now)) = (recent.front()?, recent.back()?);
    let span = end.duration_since(start);
    if span < Duration::from_secs(5) || copied_now <= copied_then {
        return None;
    }
    let seconds = remaining as f64 * span.as_secs_f64() / (copied_now - copied_then) as f64;
    Some(match seconds as u64 {
        0..5 => "Almost done".into(),
        s @ 5..90 => format!("About {} seconds left", s.div_ceil(5) * 5),
        s => format!("About {} minutes left", (s + 30) / 60),
    })
}

/// The screen while the sizes of the files on the CD in `from` are found.
fn render_reading(f: &mut Frame, theme: &Theme, from: &TitleLocation) {
    if too_small(f, theme.base) {
        return;
    }
    let (body, _) = draw_copy_frame(f, theme);
    let width = usize::from(body.width).saturating_sub(4).min(MAX_PROSE_WIDTH);
    let text = format!("Reading the CD in {} …", display_path(from.title.parent().unwrap_or(&from.title)));
    for (i, line) in wrap_plain(&text, width).iter().enumerate().take(usize::from(body.height.saturating_sub(1))) {
        f.render_widget(
            Paragraph::new(line.as_str()),
            row_rect(Rect::new(body.x + 2, body.y + 1, width as u16, body.height.saturating_sub(1)), i),
        );
    }
}

/// The frame and title bar of the copy screen; returns the body and footer areas.
fn draw_copy_frame(f: &mut Frame, theme: &Theme) -> (Rect, Rect) {
    let (header, body, footer) = draw_frame(f, theme);
    draw_title_bar(f.buffer_mut(), header, header, &TitleBar::centred(&format!("{APP_NAME} · Copy the CD to this computer")), theme);
    (body, footer)
}

struct CopyScreen<'a> {
    from: &'a TitleLocation,
    /// The folder the files are copied to.
    to: PathBuf,
    /// Bytes to copy for an exact copy.
    whole: u64,
    /// OBJ.aaa's length without the filler at its end (see `orc::needed_length`), and the bytes to
    /// copy then; None if it has no filler, so only an exact copy is offered.
    just_data: Option<(u64, u64)>,
    /// Chosen: copy just the data, not the filler.
    small: bool,
    /// Space free where they go, if known.
    free: Option<u64>,
    /// The copy, once started.
    copying: Option<Arc<Progress>>,
    /// The copy's progress over the last `RATE_WINDOW`, for the time left.
    recent: VecDeque<(Instant, u64)>,
    /// Esc was pressed while copying: waiting for the copy to stop and clean up.
    cancelling: bool,
    /// Where the choices were last drawn (just the data, everything), for clicks.
    choice_rows: Cell<[Option<Rect>; 2]>,
}

/// What a key on the copy screen asks for.
#[derive(Debug, PartialEq, Eq)]
enum CopyKey {
    Stay,
    /// Back to where the copy was offered.
    Leave,
    /// Start copying.
    Start,
}

impl CopyScreen<'_> {
    /// Before copying: ↑↓ and Tab choose, Enter starts, and Esc, Backspace or Ctrl+C go back.
    /// While copying, only Esc and Ctrl+C cancel it, so a stray Backspace can't stop a long copy.
    fn on_key(&mut self, k: &KeyEvent) -> CopyKey {
        let ctrl_c = matches!(k.code, KeyCode::Char('c' | 'C')) && ctrl(k);
        let cancel = k.code == KeyCode::Esc || ctrl_c;
        if let Some(progress) = &self.copying {
            if cancel {
                progress.cancel();
                self.cancelling = true;
            }
            return CopyKey::Stay;
        }
        match k.code {
            _ if cancel || k.code == KeyCode::Backspace => return CopyKey::Leave,
            KeyCode::Up if self.just_data.is_some() => self.small = true,
            KeyCode::Down => self.small = false,
            KeyCode::Tab | KeyCode::BackTab if self.just_data.is_some() => self.small = !self.small,
            KeyCode::Enter if self.fits() => return CopyKey::Start,
            _ => {}
        }
        CopyKey::Stay
    }

    /// OBJ.aaa's length in the copy chosen: None to copy it whole.
    fn title_length(&self) -> Option<u64> {
        self.just_data.filter(|_| self.small).map(|(length, _)| length)
    }

    /// Bytes to copy for the copy chosen.
    fn total(&self) -> u64 {
        self.just_data.filter(|_| self.small).map_or(self.whole, |(_, total)| total)
    }

    /// Whether there's room for the copy (or the free space isn't known).
    fn fits(&self) -> bool {
        self.free.is_none_or(|free| free >= self.total())
    }

    fn render(&self, f: &mut Frame, theme: &Theme) {
        if too_small(f, theme.base) {
            return;
        }
        let (body, footer) = draw_copy_frame(f, theme);
        let keys = match (&self.copying, self.fits()) {
            (Some(_), _) if self.cancelling => " Cancelling…",
            (Some(_), _) => " Esc cancel",
            (None, true) if self.just_data.is_some() => " ↑↓ choose  Enter copy  Esc back",
            (None, true) => " Enter copy  Esc back",
            (None, false) if self.just_data.is_some() => " ↑↓ choose  Esc back",
            (None, false) => " Esc back",
        };
        f.render_widget(Paragraph::new(keys).style(theme.footer), footer);

        let width = usize::from(body.width).saturating_sub(4).min(MAX_PROSE_WIDTH);
        let column = Rect::new(body.x + 2, body.y + 1, width as u16, body.height.saturating_sub(1));
        let mut rows: Vec<(String, Style)> = Vec::new();
        // A paragraph and the blank line after it.
        let para = |rows: &mut Vec<(String, Style)>, text: &str, style: Style| {
            rows.extend(wrap_plain(text, width).into_iter().map(|l| (l, style)));
            rows.push((String::new(), style));
        };
        let from = display_path(self.from.title.parent().unwrap_or(&self.from.title));
        let to = display_path(&self.to);
        let total = self.total();
        match &self.copying {
            None => para(
                &mut rows,
                &format!("ORC-TUI will copy the data files (OBJ.aaa and CNT.IDX) from the CD in {from} to {to}, and read them from there from now on, so the CD won't be needed. Copying from a CD can take a few minutes."),
                Style::default(),
            ),
            Some(_) => para(&mut rows, &format!("Copying the data files (OBJ.aaa and CNT.IDX, {}) from the CD in {from} to {to}.", size(total)), Style::default()),
        }
        // Where each choice is drawn, for clicks: just the data, then everything.
        let mut choice_rows = [None; 2];
        if let (None, Some((_, small))) = (&self.copying, self.just_data) {
            let filler = size(self.whole.saturating_sub(small));
            let choices = [
                (
                    true,
                    format!("Just the data ({})", size(small)),
                    format!("Leaves out {filler} of filler that only pads out the CD. Neither ORC-TUI nor the original viewer reads it."),
                ),
                (false, format!("Everything ({})", size(self.whole)), "An exact copy of the CD's two files.".to_string()),
            ];
            for (small, label, detail) in choices {
                let chosen = small == self.small;
                choice_rows[usize::from(!small)] = Some(rows.len());
                rows.push((format!("{} {label}", if chosen { '▸' } else { ' ' }), if chosen { theme.selected } else { theme.header }));
                rows.extend(wrap_plain(&detail, width.saturating_sub(4)).into_iter().map(|l| (format!("    {l}"), theme.footer)));
            }
            rows.push((String::new(), Style::default()));
        }
        para(&mut rows, &format!("The copy is for your own use only. The CD's license says: \u{201c}{LICENSE}\u{201d}"), Style::default());
        match (&self.copying, self.free) {
            (Some(progress), _) => {
                let copied = progress.copied().min(total);
                let bar_width = BAR_WIDTH.min(width);
                let done = (copied as f64 / total.max(1) as f64 * bar_width as f64) as usize;
                let percent = copied * 100 / total.max(1);
                let bar = format!("{}{}", "█".repeat(done), "░".repeat(bar_width - done));
                rows.push(("This can take a few minutes; the library opens when it's done.".into(), theme.footer));
                rows.push((bar, theme.header));
                rows.push((format!("{} of {} ({percent}%)", size(copied), size(total)), Style::default()));
                rows.push((time_left(total - copied, &self.recent).unwrap_or_default(), theme.footer));
            }
            (None, Some(free)) if !self.fits() => para(
                &mut rows,
                &format!("There isn't room: the copy needs {}, and {} is free there.", size(total), size(free)),
                theme.error,
            ),
            (None, Some(free)) => para(&mut rows, &format!("{} free there.", size(free)), theme.footer),
            (None, None) => {}
        }
        for (i, (text, style)) in rows.iter().enumerate().take(usize::from(column.height)) {
            f.render_widget(Paragraph::new(text.as_str()).style(*style), row_rect(column, i));
        }
        self.choice_rows.set(choice_rows.map(|i| i.filter(|&i| i < usize::from(column.height)).map(|i| row_rect(column, i))));
    }

    /// A click on a choice chooses it.
    fn on_click(&mut self, column: u16, row: u16) {
        let at = Position::new(column, row);
        if let Some(i) = self.choice_rows.get().iter().position(|r| r.is_some_and(|r| r.contains(at))) {
            self.small = i == 0;
        }
    }
}

/// A copy running on its own thread. If the app is told to stop, `shutdown` deletes what it had
/// copied; if the screen is left before it ends (the terminal failing), it's cancelled, and
/// waited for while it deletes what it had copied.
struct Job {
    progress: Arc<Progress>,
    thread: Option<JoinHandle<io::Result<TitleLocation>>>,
}

impl Job {
    fn start(progress: Arc<Progress>, copy: impl FnOnce() -> io::Result<TitleLocation> + Send + 'static) -> Job {
        shutdown::set_copy(Some(progress.clone()));
        Job { progress, thread: Some(std::thread::spawn(copy)) }
    }

    fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// The copy's result, once it has ended; None if it panicked.
    fn result(mut self) -> Option<io::Result<TitleLocation>> {
        self.thread.take()?.join().ok()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        shutdown::set_copy(None);
        if let Some(thread) = self.thread.take() {
            self.progress.cancel();
            let _ = thread.join();
        }
    }
}

/// Shows what copying the CD in `from` involves, with a choice between just the data and an exact
/// copy, and copies it to this computer on Enter (see `copy::copy_data`), then opens the copy (in
/// reduced memory mode if `reduced`). Esc goes back before the copy starts and cancels it after.
pub(super) fn copy_screen(terminal: &mut DefaultTerminal, theme: &Theme, from: &TitleLocation, reduced: bool) -> io::Result<Copied> {
    let Some(to) = crate::settings::data_dir() else {
        return Ok(Copied::Failed("ORC-TUI can't tell where to put the copy: there's no home folder.".into()));
    };
    // Finding the sizes reads the CD, which takes a moment or two if it has to spin up.
    terminal.draw(|f| render_reading(f, theme, from))?;
    let title_length = orc::needed_length(&from.title);
    let (whole, just_data) = match (copy::total_size(from, None), title_length.map(|l| copy::total_size(from, Some(l)))) {
        (Ok(whole), Some(Ok(small))) => (whole, title_length.map(|l| (l, small))),
        (Ok(whole), _) => (whole, None),
        (Err(e), _) => return Ok(Copied::Failed(format!("Couldn't read the CD: {e}"))),
    };
    let mut screen = CopyScreen {
        from,
        free: copy::free_space(&to),
        to,
        whole,
        just_data,
        small: just_data.is_some(),
        copying: None,
        recent: VecDeque::new(),
        cancelling: false,
        choice_rows: Cell::default(),
    };
    let mut job: Option<Job> = None;
    let (mut redraw, mut next_tick) = (true, Instant::now());
    loop {
        if let Some(progress) = &screen.copying {
            let now = Instant::now();
            if now >= next_tick {
                screen.recent.push_back((now, progress.copied()));
                while screen.recent.front().is_some_and(|&(when, _)| now.duration_since(when) > RATE_WINDOW) {
                    screen.recent.pop_front();
                }
                next_tick = now + TICK;
                redraw = true;
            }
        }
        if std::mem::take(&mut redraw) {
            terminal.draw(|f| screen.render(f, theme))?;
        }
        if job.as_ref().is_some_and(Job::is_finished) {
            let result = job.take().and_then(Job::result);
            return Ok(match result {
                Some(Ok(copied)) => match Title::open(&copied.title, reduced) {
                    Ok(title) => Copied::Done(Box::new((title, copied))),
                    Err(e) => Copied::Failed(format!("Copied, but couldn't read the copy: {e}")),
                },
                Some(Err(e)) if e.kind() == io::ErrorKind::Interrupted => Copied::Cancelled,
                Some(Err(e)) => Copied::Failed(format!("Couldn't copy the CD: {e}")),
                None => Copied::Failed("Couldn't copy the CD.".into()),
            });
        }
        // While copying, wake up a few times a second to move the progress bar.
        let wait = if job.is_some() { next_tick.saturating_duration_since(Instant::now()) } else { Duration::from_secs(60) };
        if !event::poll(wait)? {
            continue;
        }
        // Mouse capture is on, so mouse movement is reported constantly; it, key releases (which
        // Windows reports) and the rest are skipped without drawing again.
        let k = match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => k,
            Event::Resize(..) => {
                redraw = true;
                continue;
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) && screen.copying.is_none() => {
                screen.on_click(m.column, m.row);
                redraw = true;
                continue;
            }
            _ => continue,
        };
        redraw = true;
        match screen.on_key(&k) {
            CopyKey::Stay => {}
            CopyKey::Leave => return Ok(Copied::Cancelled),
            CopyKey::Start => {
                let progress = Arc::new(Progress::default());
                let (from, to, length, shared) = (
                    TitleLocation { title: from.title.clone(), index: from.index.clone() },
                    screen.to.clone(),
                    screen.title_length(),
                    progress.clone(),
                );
                job = Some(Job::start(progress.clone(), move || copy::copy_data(&from, &to, length, &shared)));
                screen.copying = Some(progress);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;
    use crate::settings::Settings;
    use crate::tui::options::Prefs;
    use ratatui::{backend::TestBackend, Terminal};
    use std::path::Path;

    #[test]
    fn sizes_and_times_read_naturally() {
        assert_eq!(size(458_552_376 + 1_513), "459 MB");
        assert_eq!(size(120_400_000_000), "120.4 GB");
        // Progress over `seconds` at `speed` bytes a second.
        let at = |seconds: u64, speed: u64| {
            let start = Instant::now();
            VecDeque::from([(start, 0), (start + Duration::from_secs(seconds), seconds * speed)])
        };
        assert_eq!(time_left(400_000_000, &at(3, 3_000_000)), None, "too soon to tell");
        assert_eq!(time_left(360_000_000, &at(10, 3_000_000)).as_deref(), Some("About 2 minutes left"));
        assert_eq!(time_left(60_000_000, &at(10, 3_000_000)).as_deref(), Some("About 20 seconds left"));
        assert_eq!(time_left(1_000_000, &at(10, 3_000_000)).as_deref(), Some("Almost done"));
        assert_eq!(time_left(1_000_000, &at(10, 0)), None, "stalled");
    }

    fn text(screen: &CopyScreen, w: u16, h: u16) -> String {
        let theme = Prefs::load(&Settings::default()).current_theme().clone();
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| screen.render(f, &theme)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..h).map(|y| (0..w).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim().to_string()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn says_it_is_reading_the_cd_before_the_sizes_are_known() {
        let from = TitleLocation {
            title: Path::new("/run/media/alice/OBJROM107/obj.aaa").into(),
            index: Path::new("/run/media/alice/OBJROM107/cnt.idx").into(),
        };
        let theme = Prefs::load(&Settings::default()).current_theme().clone();
        for (w, h) in [(100, 30), (75, 24), (74, 24), (75, 23), (1, 1)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| render_reading(f, &theme, &from)).unwrap();
            let shown: String = terminal.backend().buffer().content().iter().map(|c| c.symbol()).collect();
            assert_eq!(shown.contains("Reading the CD in /run/media/alice/OBJROM107 …"), w >= 75 && h >= 24);
        }
    }

    #[test]
    fn says_where_the_copy_goes_quotes_the_license_and_shows_progress() {
        let from = TitleLocation {
            title: Path::new("/run/media/alice/OBJROM107/obj.aaa").into(),
            index: Path::new("/run/media/alice/OBJROM107/cnt.idx").into(),
        };
        let mut screen = CopyScreen {
            from: &from,
            to: "/home/alice/.local/share/orc-tui".into(),
            whole: 459_000_000,
            just_data: Some((26_552_320, 26_553_833)),
            small: true,
            free: Some(100_000_000_000),
            copying: None,
            recent: VecDeque::new(),
            cancelling: false,
            choice_rows: Cell::default(),
        };
        let shown = text(&screen, 100, 30);
        assert!(shown.contains("from the CD in /run/media/alice/OBJROM107 to /home/alice/.local/share/orc-tui"));
        assert!(shown.contains("Copying from a CD can take a few minutes."));
        assert!(shown.contains("▸ Just the data (27 MB)") && shown.contains("Leaves out 432 MB of filler"));
        assert!(shown.contains("Everything (459 MB)") && !shown.contains("▸ Everything"));
        assert!(shown.contains("An exact copy of the CD's two files."));
        assert!(shown.contains("your own personal research and enjoyment"));
        assert!(shown.contains("100.0 GB free there.") && shown.contains("↑↓ choose  Enter copy  Esc back"));
        // A click chooses either one.
        let [Some(small_row), Some(whole_row)] = screen.choice_rows.get() else { panic!("both choices drawn") };
        screen.on_click(whole_row.x + 3, whole_row.y);
        assert!(!screen.small);
        screen.on_click(whole_row.x + 3, whole_row.y + 1);
        assert!(!screen.small, "the line under a choice describes it");
        screen.on_click(small_row.x, small_row.y);
        assert!(screen.small);

        // Room for just the data, but not for everything.
        screen.free = Some(200_000_000);
        assert!(!text(&screen, 100, 30).contains("There isn't room"));
        screen.small = false;
        let shown = text(&screen, 100, 30);
        assert!(shown.contains("▸ Everything (459 MB)"));
        assert!(shown.contains("There isn't room: the copy needs 459 MB, and 200 MB is free there."));
        assert!(!shown.contains("Enter copy"));
        assert_eq!(screen.title_length(), None);
        screen.small = true;
        assert_eq!(screen.title_length(), Some(26_552_320));

        screen.copying = Some(Arc::new(Progress::default()));
        let shown = text(&screen, 100, 30);
        assert!(shown.contains("0 MB of 27 MB (0%)") && shown.contains("Esc cancel"));
        assert!(shown.contains("This can take a few minutes; the library opens when it's done."));
        assert!(!shown.contains("Just the data"), "the choice is made");
        for (w, h) in [(1, 1), (74, 24), (75, 23), (75, 24)] {
            text(&screen, w, h);
        }

        // A file without the filler: only an exact copy, with no choice.
        screen.copying = None;
        screen.just_data = None;
        screen.free = None;
        let shown = text(&screen, 100, 30);
        assert!(!shown.contains("Just the data") && shown.contains(" Enter copy  Esc back"));
        assert_eq!(screen.title_length(), None);
    }

    #[test]
    fn backspace_goes_back_but_never_cancels_a_copy() {
        let from = TitleLocation { title: Path::new("/cd/obj.aaa").into(), index: Path::new("/cd/cnt.idx").into() };
        let mut screen = CopyScreen {
            from: &from,
            to: "/data".into(),
            whole: 459_000_000,
            just_data: Some((26_552_320, 26_553_833)),
            small: true,
            free: None,
            copying: None,
            recent: VecDeque::new(),
            cancelling: false,
            choice_rows: Cell::default(),
        };
        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let ctrl_c = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        // Before copying: Esc, Backspace and Ctrl+C (either case) go back; ↓ and Enter choose and start.
        for k in [key(KeyCode::Esc), key(KeyCode::Backspace), ctrl_c('c'), ctrl_c('C')] {
            assert_eq!(screen.on_key(&k), CopyKey::Leave, "{k:?}");
        }
        assert_eq!(screen.on_key(&key(KeyCode::Down)), CopyKey::Stay);
        assert!(!screen.small);
        assert_eq!(screen.on_key(&key(KeyCode::Enter)), CopyKey::Start);

        // While copying, Backspace does nothing; Esc cancels.
        screen.copying = Some(Arc::new(Progress::default()));
        assert_eq!(screen.on_key(&key(KeyCode::Backspace)), CopyKey::Stay);
        assert!(!screen.cancelling, "Backspace doesn't cancel the copy");
        assert_eq!(screen.on_key(&key(KeyCode::Esc)), CopyKey::Stay);
        assert!(screen.cancelling);
    }

    /// A copy whose screen is left before it ends is cancelled, and waited for.
    #[test]
    fn a_copy_left_unfinished_is_cancelled() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let progress = Arc::new(Progress::default());
        let (shared, ended) = (progress.clone(), Arc::new(AtomicBool::new(false)));
        let ended_too = ended.clone();
        let job = Job::start(progress, move || {
            // The copy's loop, until cancelled.
            while !shared.is_cancelled() {
                std::thread::sleep(Duration::from_millis(1));
            }
            ended_too.store(true, Ordering::Relaxed);
            Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
        });
        assert!(!job.is_finished());
        drop(job);
        assert!(ended.load(Ordering::Relaxed), "cancelled, and waited for");
    }
}
