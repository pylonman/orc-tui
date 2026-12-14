//! glibc's allocator, which a plain `cargo build` on most Linux systems uses.
//!
//! glibc gives each large block (128 KB and up, at first) its own mapping, which goes back to the
//! system as soon as it's freed. But each time it frees one, it raises that size to the freed
//! block's and lets more free memory build up before giving any back. The text of the CD is one
//! 13.4 MB block, so after reduced memory mode had been switched on and off once, the next copy of
//! it came from glibc's shared pool, and switching reduced memory on again kept those megabytes.
//! Setting the size once makes glibc keep it, and stop raising either limit.

use std::ffi::c_int;

extern "C" {
    fn mallopt(param: c_int, value: c_int) -> c_int;
}

/// `M_MMAP_THRESHOLD` in glibc's malloc.h.
const M_MMAP_THRESHOLD: c_int = -3;

/// glibc's own starting value.
const MMAP_THRESHOLD: c_int = 128 * 1024;

/// Fixes the size from which blocks get their own mapping.
pub fn configure() {
    // SAFETY: mallopt only stores a setting. It returns 0 for a value it rejects, which then leaves
    // glibc as it was.
    unsafe {
        mallopt(M_MMAP_THRESHOLD, MMAP_THRESHOLD);
    }
}

#[cfg(test)]
mod tests {
    use super::configure;
    use std::hint::black_box;

    /// This process's anonymous memory in use, in bytes (`RssAnon` in /proc/self/status).
    fn anon_memory() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
        let line = status.lines().find(|l| l.starts_with("RssAnon:")).expect("RssAnon in /proc/self/status");
        line.split_whitespace().nth(1).and_then(|kb| kb.parse::<usize>().ok()).expect("RssAnon in kB") * 1024
    }

    /// Set in the process `large_blocks_go_back_when_freed` runs itself in.
    const ALONE: &str = "ORC_TUI_TEST_ALONE";

    /// The text of the CD freed after a larger block was: without `configure`, glibc would have
    /// taken it from its shared pool and kept it there. Measured in a process of its own, since
    /// tests running alongside change this one's memory.
    #[test]
    fn large_blocks_go_back_when_freed() {
        if std::env::var_os(ALONE).is_none() {
            let module = module_path!().split_once("::").map_or("", |(_, m)| m);
            let name = format!("{module}::large_blocks_go_back_when_freed");
            let exe = std::env::current_exe().expect("the test program");
            // Its output is shown only if it fails, so it doesn't mix with this run's.
            let out = std::process::Command::new(exe).args(["--exact", &name]).env(ALONE, "1").output().expect("run the test alone");
            assert!(out.status.success(), "{name} failed in a process of its own:\n{}", String::from_utf8_lossy(&out.stdout));
            return;
        }
        configure();
        drop(black_box(vec![1u8; 20 << 20]));
        let text = black_box(vec![1u8; 13_400_000]);
        let during = anon_memory();
        drop(text);
        let after = anon_memory();
        assert!(during.saturating_sub(after) >= 10_000_000, "kept a freed 13.4 MB block: {during} bytes before, {after} after");
    }
}
