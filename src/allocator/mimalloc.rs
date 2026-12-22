//! The allocator of musl builds, such as the Linux release: mimalloc, since with musl's own allocator
//! decoding and searching take about twice as long, and layout about 60% longer.
//!
//! mimalloc's defaults suit programs that allocate and free all the time: it keeps freed memory
//! to reuse it, and where transparent huge pages are set to "always", the kernel backs that
//! memory with 2 MB pages. This program frees most of what it allocates while opening the data and
//! then mostly waits for keys, so those defaults kept a lot of memory it no longer used.
//! `configure` makes mimalloc give freed memory back at once and turns huge pages off.

use std::ffi::{c_int, c_long};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

extern "C" {
    fn mi_version() -> c_int;
    fn mi_option_set(option: c_int, value: c_long);
}

/// The mimalloc version the option numbers below are from, as `mi_version() / 100`: 3.3.
const MIMALLOC_VERSION: c_int = 303;

// mimalloc's option numbers (`mi_option_e` in mimalloc.h). The mimalloc crate doesn't export them
// for the version it builds, so they're copied here. A build with another version (one that
// didn't use Cargo.lock, say) leaves the options at their defaults rather than set the wrong ones,
// and the test below fails until the numbers are checked again.
const ARENA_EAGER_COMMIT: c_int = 4;
const PURGE_DELAY: c_int = 15;
const ALLOW_THP: c_int = 43;

/// Turns transparent huge pages off and sets mimalloc's options. Called first thing in `main`.
pub fn configure() {
    disable_huge_pages();
    // SAFETY: mi_version takes nothing and returns an integer.
    if unsafe { mi_version() } / 100 != MIMALLOC_VERSION {
        return;
    }
    // SAFETY: mi_option_set only stores an option's value.
    unsafe {
        // Commit memory as it's used, not a whole arena up front.
        mi_option_set(ARENA_EAGER_COMMIT, 0);
        // Hand freed memory back to the system at once, not after a second (mimalloc does that
        // only when it next runs, which an idle program may not do).
        mi_option_set(PURGE_DELAY, 0);
        // mimalloc's own huge-page switch, for what it allocates from here on.
        mi_option_set(ALLOW_THP, 0);
    }
}

/// No transparent huge pages for this process from here on. mimalloc applies its `allow_thp`
/// option when it starts, before `main`, so setting that option is too late on its own. Fails only
/// on kernels older than 3.15, which then keep using huge pages as before.
#[cfg(target_os = "linux")]
fn disable_huge_pages() {
    use std::ffi::c_ulong;
    extern "C" {
        fn prctl(option: c_int, ...) -> c_int;
    }
    const PR_SET_THP_DISABLE: c_int = 41;
    let (on, zero): (c_ulong, c_ulong) = (1, 0);
    // SAFETY: prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0) sets a flag on this process and takes no
    // pointers.
    unsafe {
        prctl(PR_SET_THP_DISABLE, on, zero, zero, zero);
    }
}

/// `prctl` is Linux's; every musl target Rust has is Linux, but other systems have nothing to do.
#[cfg(not(target_os = "linux"))]
fn disable_huge_pages() {}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" {
        fn mi_option_get(option: c_int) -> c_long;
    }

    /// Nothing calls `configure` in tests, so each option still has its default, which is checked
    /// here to catch option numbers that no longer match. (`MIMALLOC_` environment variables
    /// change the defaults and would fail this test.)
    #[test]
    fn option_numbers_match_mimalloc() {
        // SAFETY: both functions take and return plain integers.
        let (version, eager_commit, purge_delay, allow_thp) =
            unsafe { (mi_version(), mi_option_get(ARENA_EAGER_COMMIT), mi_option_get(PURGE_DELAY), mi_option_get(ALLOW_THP)) };
        assert_eq!(version / 100, MIMALLOC_VERSION, "mimalloc {version}: check the option numbers in allocator/mimalloc.rs");
        assert_eq!((eager_commit, purge_delay, allow_thp), (2, 1000, 1));
    }
}
