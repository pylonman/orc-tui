//! ORC-TUI - an unofficial, third-party terminal reader for the data files of the Objectivism
//! Research CD-ROM (ORC). It opens only the CD's OBJ.aaa and CNT.IDX.
//!
//! ORC-TUI is not affiliated with or endorsed by the publishers of the Objectivism Research CD-ROM.
//! It does not include any of the CD's content and does not replace the product: it needs the data
//! files (OBJ.aaa and CNT.IDX) from an original copy of the CD.
//!
//! Run `orc-tui` with no arguments; everything happens in the app. It finds the data files by
//! itself (the folder chosen last time, the current folder, the program's folder, and the folders
//! the CD's setup used on Windows or under Wine or CrossOver), or offers the CD in a drive and asks
//! for a folder. `orc-tui --help` prints a
//! short summary and `orc-tui --version` the version.
//!
//! Settings, bookmarks and margin notes are saved in the platform's config folder (see
//! `settings.rs`). Works on both the original OBJ.aaa (with its 432 MB SPACEFILE.XYZ padding) and
//! copies with the padding stripped off the end, which is how it copies the CD by default (see
//! `copy.rs`).

#[cfg(target_os = "linux")]
mod allocator;
mod bookmarks;
mod copy;
mod layout;
mod marginalia;
mod orc;
mod search;
mod settings;
mod tui;

use std::io::Write;
use std::process::ExitCode;

fn help() {
    println!("ORC-TUI {} - unofficial third-party reader for Objectivism Research CD-ROM data files", env!("CARGO_PKG_VERSION"));
    println!("Not affiliated with or endorsed by the publishers of the CD-ROM. Requires the data files");
    println!("(OBJ.aaa and CNT.IDX) from an original copy of the CD; it does not replace the product.");
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    allocator::configure();
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] => {}
        ["-h" | "--help"] => {
            help();
            return ExitCode::SUCCESS;
        }
        ["-V" | "--version"] => {
            println!("orc-tui {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        [first, ..] => {
            // The first argument that isn't allowed: anything after an option, or the first.
            let option = matches!(first, "-h" | "--help" | "-V" | "--version");
            eprintln!("orc-tui: unexpected argument '{}'; the only options are --help and --version", args[usize::from(option)]);
            return ExitCode::from(2);
        }
    }
    match tui::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Not eprintln!, which panics if the terminal has been closed.
            let _ = writeln!(std::io::stderr(), "error: {e}");
            ExitCode::from(1)
        }
    }
}
