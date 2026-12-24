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
