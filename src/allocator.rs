//! Sets up the memory allocator of Linux builds, first thing in `main`, so that memory the program
//! has finished with goes back to the system. Windows and macOS builds use their system's allocator
//! as it is: both hand large blocks straight back.

#[cfg(target_env = "gnu")]
mod glibc;
#[cfg(target_env = "musl")]
mod mimalloc;

/// Sets up this build's allocator. Called first thing in `main`.
pub fn configure() {
    #[cfg(target_env = "gnu")]
    glibc::configure();
    #[cfg(target_env = "musl")]
    mimalloc::configure();
}
