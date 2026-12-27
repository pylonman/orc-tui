//! Copying the CD's data files (OBJ.aaa and CNT.IDX) to this computer, so the CD isn't needed to
//! read. The copy runs on its own thread and reports its progress through `Progress`, which can
//! also cancel it.

use crate::orc::{self, TitleLocation};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The files copied, under the names they're given in the copy, small one first.
const FILES: [&str; 2] = ["CNT.IDX", "OBJ.aaa"];

/// How much is read from the CD at a time, and so how often progress and cancelling are checked:
/// while a CD spins up, a read this size can take most of a second.
const CHUNK: usize = 256 << 10;

/// A copy's progress, shared between the thread copying and the screen showing it.
#[derive(Default)]
pub struct Progress {
    copied: AtomicU64,
    cancel: AtomicBool,
    /// The files being written under temporary names, for `abandon` to delete. Held while one is
    /// made or the files are renamed, so `abandon` comes before or after, never in the middle.
    partials: Mutex<Vec<PathBuf>>,
}

impl Progress {
    /// Bytes copied so far.
    pub fn copied(&self) -> u64 {
        self.copied.load(Ordering::Relaxed)
    }

    /// Asks the copy to stop; it deletes what it had copied and fails with `ErrorKind::Interrupted`.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Cancels the copy and deletes what it had copied now, rather than waiting for it to: for
    /// when the app is about to end. A file still open is deleted once it's closed.
    pub fn abandon(&self) {
        let mut partials = self.partials();
        self.cancel();
        for path in partials.drain(..) {
            let _ = fs::remove_file(path);
        }
    }

    #[cfg(test)]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn cancelled(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        Ok(())
    }

    fn partials(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        self.partials.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the file `path`, to be written and then renamed by `keep`, unless the copy has
    /// been cancelled.
    fn create_partial(&self, path: PathBuf) -> io::Result<(Partial, fs::File)> {
        let mut partials = self.partials();
        self.cancelled()?;
        let file = fs::File::create(&path)?;
        partials.push(path.clone());
        Ok((Partial(path), file))
    }

    /// Gives each partial file its real name, unless the copy has been cancelled.
    fn keep(&self, files: Vec<(Partial, PathBuf)>) -> io::Result<()> {
        let mut partials = self.partials();
        self.cancelled()?;
        for (mut partial, target) in files {
            fs::rename(&partial.0, &target)?;
            // Renamed: nothing left to delete.
            partials.retain(|p| *p != partial.0);
            partial.0 = PathBuf::new();
        }
        Ok(())
    }
}

/// The two files in `from`, in the order of `FILES`.
fn sources(from: &TitleLocation) -> [&Path; 2] {
    [&from.index, &from.title]
}

/// The size of the files to copy, in bytes, with OBJ.aaa cut to `title_length` if given (see
/// `orc::needed_length`).
pub fn total_size(from: &TitleLocation, title_length: Option<u64>) -> io::Result<u64> {
    Ok(fs::metadata(&from.index)?.len() + title_length.map_or_else(|| fs::metadata(&from.title).map(|m| m.len()), Ok)?)
}

/// The space free in `dir` for new files, in bytes, if it can be found out. A folder that doesn't
/// exist yet counts as the nearest one above it that does.
pub fn free_space(dir: &Path) -> Option<u64> {
    let dir = dir.ancestors().find(|d| d.is_dir())?;
    #[cfg(windows)]
    return windows::free_space(dir);
    #[cfg(not(windows))]
    {
        let output = std::process::Command::new("df").arg("-Pk").arg("--").arg(dir).output().ok()?;
        output.status.success().then(|| df_available(&String::from_utf8_lossy(&output.stdout)))?
    }
}

/// The space available in POSIX `df -Pk` output, in bytes: a header line, then
/// `<file system> <blocks> <used> <available> <capacity> <mounted on>` in KiB. The file system's
/// name and the folder may contain spaces (macOS's "map auto_home"), so the numbers are found as
/// the three before the capacity, the first word ending in %.
#[cfg(any(not(windows), test))]
fn df_available(output: &str) -> Option<u64> {
    let words: Vec<&str> = output.lines().nth(1)?.split_whitespace().collect();
    let number = |w: &str| w.parse::<u64>().is_ok();
    let capacity =
        (4..words.len()).find(|&i| words[i].strip_suffix('%').is_some_and(number) && words[i - 3..i].iter().all(|w| number(w)))?;
    words[capacity - 1].parse::<u64>().ok()?.checked_mul(1024)
}

#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free_to_caller: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
    }

    pub(super) fn free_space(dir: &Path) -> Option<u64> {
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; `free` is a valid u64 to write,
        // and the other two outputs may be null.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }
}

/// A file being written: deleted when dropped unless kept, so a failed or cancelled copy leaves
/// nothing behind.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

/// Copies `from` to `target` in chunks, only its first `length` bytes if given, adding to
/// `progress` as it goes, and flushes it to disk.
fn copy_file(from: &Path, mut target: fs::File, length: Option<u64>, progress: &Progress) -> io::Result<()> {
    let mut source = fs::File::open(from)?.take(length.unwrap_or(u64::MAX));
    let mut buffer = vec![0; CHUNK];
    loop {
        progress.cancelled()?;
        let n = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        target.write_all(&buffer[..n])?;
        progress.copied.fetch_add(n as u64, Ordering::Relaxed);
    }
    target.sync_all()
}

/// Copies OBJ.aaa and CNT.IDX from `from` into the folder `to` (made if need be), under those names,
/// with OBJ.aaa cut to `title_length` if given (see `orc::needed_length`). Each is written under a
/// temporary name and checked for size; only when both are complete do they take their real
/// names, replacing any earlier copy. Returns where they are.
pub fn copy_data(from: &TitleLocation, to: &Path, title_length: Option<u64>, progress: &Progress) -> io::Result<TitleLocation> {
    fs::create_dir_all(to)?;
    let mut partials = Vec::new();
    for ((source, name), length) in sources(from).into_iter().zip(FILES).zip([None, title_length]) {
        // The process ID keeps two windows copying at once from writing to the same file.
        let (partial, file) = progress.create_partial(to.join(format!("{name}.{}.part", std::process::id())))?;
        copy_file(source, file, length, progress)?;
        let (want, got) = (length.map_or_else(|| fs::metadata(source).map(|m| m.len()), Ok)?, fs::metadata(&partial.0)?.len());
        if want != got {
            return Err(io::Error::other(format!("{name} came out {got} bytes long instead of {want}")));
        }
        partials.push((partial, to.join(name)));
    }
    progress.keep(partials)?;
    orc::locate_title(to).ok_or_else(|| io::Error::other("the copied files can't be found"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with made-up OBJ.aaa and CNT.IDX, named in lower case as on the CD, standing for
    /// a CD; removed when dropped.
    struct FakeCd(PathBuf);

    impl FakeCd {
        fn new(name: &str, size: usize) -> FakeCd {
            let dir = std::env::temp_dir().join(format!("orc-tui-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("obj.aaa"), (0..size).map(|i| (i % 251) as u8).collect::<Vec<u8>>()).unwrap();
            fs::write(dir.join("cnt.idx"), "contents").unwrap();
            FakeCd(dir)
        }
    }

    impl Drop for FakeCd {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn copies_both_files_under_their_usual_names() {
        // Over two chunks, so it's read in pieces.
        let cd = FakeCd::new("copy-from", 2 * CHUNK + 123);
        let from = orc::locate_title(&cd.0).unwrap();
        let to = crate::settings::data_dir().unwrap();
        let progress = Progress::default();
        let copied = copy_data(&from, &to, None, &progress).unwrap();
        assert_eq!(copied.title, to.join("OBJ.aaa"));
        assert_eq!(copied.index, to.join("CNT.IDX"));
        assert_eq!(fs::read(&copied.title).unwrap(), fs::read(&from.title).unwrap());
        assert_eq!(fs::read(&copied.index).unwrap(), b"contents");
        assert_eq!(progress.copied(), total_size(&from, None).unwrap());
        let mut left: Vec<String> = fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["CNT.IDX", "OBJ.aaa"]);
        // Copying again replaces the earlier copy; here with OBJ.aaa cut short.
        let progress = Progress::default();
        let copied = copy_data(&from, &to, Some(CHUNK as u64 + 5), &progress).unwrap();
        assert_eq!(fs::read(&copied.title).unwrap(), fs::read(&from.title).unwrap()[..CHUNK + 5]);
        assert_eq!(progress.copied(), total_size(&from, Some(CHUNK as u64 + 5)).unwrap());
    }

    /// The CD's OBJ.aaa, cut where `orc::needed_length` says, decodes as the whole does: the test
    /// `the_whole_cd_decodes_unchanged` passes on such a copy (made with `head -c`).
    #[test]
    #[ignore]
    fn the_cds_data_ends_where_its_filler_starts() {
        let (loc, _) = orc::test_data();
        // A copy already cut there has nothing left to cut.
        let whole = fs::metadata(&loc.title).unwrap().len() == 458_552_376;
        assert_eq!(orc::needed_length(&loc.title), whole.then_some(26_552_320));
    }

    #[test]
    fn a_cancelled_copy_leaves_nothing() {
        let cd = FakeCd::new("copy-cancel", 1000);
        let from = orc::locate_title(&cd.0).unwrap();
        let to = crate::settings::data_dir().unwrap();
        let progress = Progress::default();
        progress.cancel();
        let error = copy_data(&from, &to, None, &progress).err().expect("cancelled");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }

    /// `abandon` deletes the files being written at once, and none are made or renamed after.
    #[test]
    fn an_abandoned_copy_leaves_nothing() {
        let to = crate::settings::data_dir().unwrap();
        fs::create_dir_all(&to).unwrap();
        let progress = Progress::default();
        let (partial, mut file) = progress.create_partial(to.join("OBJ.aaa.part")).unwrap();
        file.write_all(b"half").unwrap();
        // Dropped later, as the copying thread would be when it next looks.
        progress.abandon();
        // Windows may list a file deleted while open until it's closed.
        if cfg!(not(windows)) {
            assert_eq!(fs::read_dir(&to).unwrap().count(), 0, "deleted with the file still open");
        }
        let error = progress.create_partial(to.join("CNT.IDX.part")).err().expect("cancelled");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let error = progress.keep(vec![(partial, to.join("OBJ.aaa"))]).expect_err("cancelled");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        drop(file);
        assert_eq!(fs::read_dir(&to).unwrap().count(), 0);
    }

    /// Cancelled once both files are copied, the copy is still cancelled: nothing is renamed.
    #[test]
    fn a_copy_cancelled_before_the_renames_leaves_nothing() {
        let to = crate::settings::data_dir().unwrap();
        fs::create_dir_all(&to).unwrap();
        fs::write(to.join("OBJ.aaa"), "an earlier copy").unwrap();
        let progress = Progress::default();
        let (partial, file) = progress.create_partial(to.join("OBJ.aaa.part")).unwrap();
        drop(file);
        progress.cancel();
        let error = progress.keep(vec![(partial, to.join("OBJ.aaa"))]).expect_err("cancelled");
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let left: Vec<_> = fs::read_dir(&to).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["OBJ.aaa"]);
        assert_eq!(fs::read(to.join("OBJ.aaa")).unwrap(), b"an earlier copy");
    }

    #[test]
    fn reads_dfs_free_space_with_spaces_in_names() {
        let df = |line: &str| df_available(&format!("Filesystem 1024-blocks Used Available Capacity Mounted on\n{line}\n"));
        assert_eq!(df("/dev/nvme0n1p2 487861252 451017724 35028300 93% /"), Some(35028300 * 1024));
        assert_eq!(df("map auto_home 0 0 0 100% /System/Volumes/Data/home"), Some(0));
        assert_eq!(df("//alice@nas/My Files 2000 1000 1000 50% /Volumes/My Files"), Some(1000 * 1024));
        assert_eq!(df("/dev/disk3s5 2000 1000 900 53% /Volumes/Disk 100 200 300 4%"), Some(900 * 1024));
        assert_eq!(df_available("df: /nowhere: No such file or directory\n"), None);
    }

    #[test]
    fn knows_the_free_space() {
        // Also for a folder that doesn't exist yet, from the one above it.
        let missing = std::env::temp_dir().join("orc-tui-no-such-folder").join("below");
        assert!(free_space(&missing).is_some_and(|n| n > 0));
    }
}
