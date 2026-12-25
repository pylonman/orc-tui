//! Sets up the memory allocator of Linux builds, first thing in `main`, so that memory the program
//! has finished with goes back to the system. Only glibc's needs it: musl's, which the Linux release
//! has, always gives a large block its own mapping and hands it back when it's freed, and so do
//! Windows' and macOS's.

#[cfg(target_env = "gnu")]
mod glibc;

/// Sets up this build's allocator. Called first thing in `main`.
pub fn configure() {
    #[cfg(target_env = "gnu")]
    glibc::configure();
}

#[cfg(test)]
mod tests {
    use super::configure;
    use crate::layout::{LaidOutChapter, LayoutKey};
    use crate::orc::{Chapter, Paragraph, Title};
    use std::hint::black_box;

    /// This process's anonymous memory in use, in bytes (`RssAnon` in /proc/self/status).
    fn anon_memory() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
        let line = status.lines().find(|l| l.starts_with("RssAnon:")).expect("RssAnon in /proc/self/status");
        line.split_whitespace().nth(1).and_then(|kb| kb.parse::<usize>().ok()).expect("RssAnon in kB") * 1024
    }

    /// Set in the process a test runs itself in.
    const ALONE: &str = "ORC_TUI_TEST_ALONE";

    /// Runs `check`, the body of this module's test `name`, in a process of its own, since tests running
    /// alongside change this one's memory.
    fn alone(name: &str, check: fn()) {
        if std::env::var_os(ALONE).is_some() {
            configure();
            return check();
        }
        let module = module_path!().split_once("::").map_or("", |(_, m)| m);
        let name = format!("{module}::{name}");
        let exe = std::env::current_exe().expect("the test program");
        // Its output is shown only if it fails, so it doesn't mix with this run's.
        let out = std::process::Command::new(exe).args(["--exact", &name]).env(ALONE, "1").output().expect("run the test alone");
        let output = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{name} failed in a process of its own:\n{output}");
        assert!(output.contains("1 passed"), "{name} didn't run:\n{output}");
    }

    /// The text of the CD, as reduced memory mode frees it, after a larger block was: without
    /// `configure`, glibc would have taken it from its shared pool and kept it there.
    #[test]
    fn large_blocks_go_back_when_freed() {
        alone("large_blocks_go_back_when_freed", || {
            drop(black_box(vec![1u8; 20 << 20]));
            let text = black_box(vec![1u8; 13_400_000]);
            let during = anon_memory();
            drop(text);
            let after = anon_memory();
            assert!(during.saturating_sub(after) >= 10_000_000, "kept a freed 13.4 MB block: {during} bytes before, {after} after");
        });
    }

    /// A chapter laid out and closed three times. It's about ten times as long as the CD's longest, so that
    /// the little an allocator keeps for itself, which differs between systems, is small beside it.
    #[test]
    fn a_long_chapter_goes_back_when_closed() {
        alone("a_long_chapter_goes_back_when_closed", || {
            let before = anon_memory();
            for _ in 0..3 {
                let mut text = Chapter::default();
                for _ in 0..50_000 {
                    text.add(Paragraph::default(), &[("Twenty words or so to a paragraph, which is enough to fill a line and wrap onto the next, as most of them do. ", None)]);
                }
                let mut text = LaidOutChapter::new(text);
                text.lay_out(&Title::empty(), LayoutKey { width: 96, ..LayoutKey::default() });
                let text = black_box(text);
                let during = anon_memory();
                let used = during.saturating_sub(before);
                assert!(used >= 10_000_000, "too little to tell: {before} bytes before, {during} with it open");
                drop(text);
                let after = anon_memory();
                assert!(
                    after.saturating_sub(before) <= used / 4,
                    "kept a closed chapter: {before} bytes before, {during} with it open, {after} after"
                );
            }
        });
    }
}
