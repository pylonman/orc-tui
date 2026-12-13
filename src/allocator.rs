//! The memory allocator of the Linux release, which is built for musl: mimalloc, since musl's own
//! allocator made decoding and layout about half as fast.
//!
//! mimalloc's defaults suit programs that allocate and free all the time: it keeps freed memory
//! to reuse it, and where transparent huge pages are set to "always", the kernel backs that
//! memory with 2 MB pages. This program frees most of what it allocates while opening the data and
//! then mostly waits for keys, so those defaults kept a lot of memory it no longer used.
//! `configure` makes mimalloc give freed memory back at once and turns huge pages off.

use std::ffi::{c_int, c_long, c_ulong};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

extern "C" {
    fn mi_option_set(option: c_int, value: c_long);
    fn prctl(option: c_int, ...) -> c_int;
}

// mimalloc's option numbers (`mi_option_e` in mimalloc.h). The mimalloc crate doesn't export them
// for the version it builds (3.3), so they're copied here. Check them again when updating
// mimalloc: the test below fails if the version or the options' defaults change.
const ARENA_EAGER_COMMIT: c_int = 4;
const PURGE_DELAY: c_int = 15;
const ALLOW_THP: c_int = 43;

const PR_SET_THP_DISABLE: c_int = 41;

/// Sets mimalloc's options. Called first thing in `main`.
pub fn configure() {
    let (on, zero): (c_ulong, c_ulong) = (1, 0);
    // SAFETY: mi_option_set only stores an option's value. prctl(PR_SET_THP_DISABLE, 1, 0, 0, 0)
    // sets a flag on this process and takes no pointers.
    unsafe {
        // Commit memory as it's used, not a whole arena up front.
        mi_option_set(ARENA_EAGER_COMMIT, 0);
        // Hand freed memory back to the system at once, not after a second (mimalloc does that
        // only when it next runs, which an idle program may not do).
        mi_option_set(PURGE_DELAY, 0);
        // No transparent huge pages. mimalloc applies this option when it starts, before main, so
        // prctl does the same for this process from here on. It fails only on kernels older than
        // 3.15, which then keep using huge pages as before.
        mi_option_set(ALLOW_THP, 0);
        prctl(PR_SET_THP_DISABLE, on, zero, zero, zero);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" {
        fn mi_version() -> c_int;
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
        assert_eq!(version / 100, 303, "mimalloc {version}: check the option numbers in allocator.rs");
        assert_eq!((eager_commit, purge_delay, allow_thp), (2, 1000, 1));
    }
}
