//! Saves the reading place when the app is told to stop rather than quit: the terminal window
//! closed (SIGHUP, or without it the terminal hanging up), logging out or `kill` (SIGTERM), or
//! Ctrl+C sent from outside (SIGINT; typed in the app, Ctrl+C is a key and quits like `q`). On
//! Windows: the console window closed, logging off or shutting down. Crashes, `kill -9` and power
//! cuts aren't covered; the place is then the one saved when the reader was last left. A copy of
//! the CD being made is cancelled, and what it had copied deleted.

use super::store_place;
use crate::bookmarks::Place;
use crate::copy::Progress;
use crate::settings::Settings;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The place on screen, updated by the event loop after each frame; None outside the reader.
static PLACE: Mutex<Option<Place>> = Mutex::new(None);

fn current() -> MutexGuard<'static, Option<Place>> {
    PLACE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records the place on screen, to be saved if the app is told to stop.
pub(super) fn set_place(place: Option<Place>) {
    *current() = place;
}

/// The copy of the CD being made, if any.
static COPY: Mutex<Option<Arc<Progress>>> = Mutex::new(None);

fn copy() -> MutexGuard<'static, Option<Arc<Progress>>> {
    COPY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records the copy being made, to be abandoned if the app is told to stop.
pub(super) fn set_copy(progress: Option<Arc<Progress>>) {
    *copy() = progress;
}

/// Writes the place on screen, if any, to the settings file, and abandons any copy being made.
fn save() {
    let progress = copy().take();
    if let Some(progress) = progress {
        progress.abandon();
    }
    let Some(place) = current().take() else { return };
    let _ = Settings::update(|s| store_place(s, &place));
}

/// Starts saving the place when the app is told to stop. Called once, at startup.
#[cfg(unix)]
pub(super) fn install() {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    use std::io;
    const SECOND: Timespec = Timespec { tv_sec: 1, tv_nsec: 0 };
    // From here these signals no longer end the app by themselves: the thread below does, once
    // the place is saved. If the thread can't start, dropping `signals` puts them back as they were.
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGHUP, SIGINT, SIGTERM]) else { return };
    let _ = std::thread::Builder::new().name("shutdown".into()).spawn(move || {
        // Besides signals, watches for the terminal hanging up without one, such as under sudo.
        // Workaround for a rare crossterm bug: `event::read` then never returns and keeps a CPU core
        // busy (https://github.com/crossterm-rs/crossterm/issues/793).
        let stdout = io::stdout();
        let signal = loop {
            if let Some(signal) = signals.pending().next() {
                break signal;
            }
            // macOS only reports HUP if asked for it. (`is_terminal` won't do: there it stays true.)
            if poll(&mut [PollFd::new(&stdout, PollFlags::HUP)], Some(&SECOND)).is_ok_and(|n| n > 0) {
                break SIGHUP;
            }
        };
        save();
        // The terminal may already be gone; if not, leave it as it was.
        // (`ratatui::restore` would print its error, and printing to a closed terminal panics.)
        let _ = ratatui::crossterm::execute!(io::stdout(), ratatui::crossterm::event::DisableMouseCapture);
        let _ = ratatui::try_restore();
        // End as the signal would have, so a shell or script sees it.
        let _ = signal_hook::low_level::emulate_default_handler(signal);
        std::process::exit(128 + signal);
    });
}

/// Starts saving the place when the app is told to stop. Called once, at startup.
#[cfg(windows)]
pub(super) fn install() {
    type Handler = unsafe extern "system" fn(u32) -> i32;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<Handler>, add: i32) -> i32;
    }
    /// Windows runs this on a thread of its own, and ends the app once it returns, or about
    /// 5 seconds after the console is closed if it hasn't.
    unsafe extern "system" fn on_event(_event: u32) -> i32 {
        save();
        0 // not handled: Windows goes on to end the app
    }
    // SAFETY: `on_event` has the signature Windows expects and lasts as long as the app.
    unsafe {
        SetConsoleCtrlHandler(Some(on_event), 1);
    }
}

#[cfg(not(any(unix, windows)))]
pub(super) fn install() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Anchor;

    #[test]
    fn the_place_on_screen_is_saved_with_the_other_settings() {
        let mut s = Settings::default();
        s.set("ui.theme", "Nord");
        s.save().expect("save");
        set_place(Some(Place { book: "ANTHEM".into(), topic: 7, anchor: Anchor::new(3, 12) }));
        save();
        let s = Settings::load();
        assert_eq!(s.get("ui.theme"), Some("Nord"));
        let keys = ["book", "topic", "paragraph", "word"].map(|k| s.get(&format!("last_place.{k}")));
        assert_eq!(keys, [Some("ANTHEM"), Some("7"), Some("3"), Some("12")]);
        assert!(current().is_none(), "saved once");
    }
}
