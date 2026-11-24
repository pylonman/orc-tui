//! Finding the Objectivism Research CD-ROM's data files (OBJ.aaa and CNT.IDX): in a folder, where
//! the CD's setup installed the program (on Windows, or under Wine or CrossOver on Linux and
//! macOS), and on a CD in a drive.
//!
//! The setup copies only the program, not the data: the original viewer reads OBJ.aaa from the CD.
//! So an install folder has the data only if someone copied it there, and the setup records where
//! it was run from (normally the CD) as SRCDIR.

use std::fs;
use std::path::{Path, PathBuf};

pub struct TitleLocation {
    /// e.g. D:\OBJ.aaa
    pub title: PathBuf,
    /// CNT.IDX, in the same folder.
    pub index: PathBuf,
}

/// Finds a file in `dir` ignoring case (a copy of the CD may have "obj.aaa" or "cnt.idx").
fn find_no_case(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// Finds OBJ.aaa and CNT.IDX, which must both be in the folder. A file path stands for the
/// folder it is in, so typing the path of OBJ.aaa itself also works.
pub fn locate_title(folder_or_file: &Path) -> Option<TitleLocation> {
    #[cfg(windows)]
    windows::no_drive_dialogs();
    let folder = match folder_or_file.parent() {
        _ if !folder_or_file.is_file() => folder_or_file,
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    Some(TitleLocation { title: find_no_case(folder, "OBJ.aaa")?, index: find_no_case(folder, "CNT.IDX")? })
}

/// The folder the CD's setup installs to by default, under Program Files (x86).
const INSTALL_FOLDER: &str = r"Oliver Computing\The Objectivism Research CDROM";

/// Windows Installer records where the CD's setup (Obj_CDROM.msi 2.0.2.0) put ui_mv32.exe under
/// `<this key>\<user SID>\Components\<the exe's component>`. The component is
/// {E4D748C3-D45A-489A-8DF7-5BCFC1953D93}, written in the Installer's packed form; S-1-5-18 is
/// an install for all users.
const INSTALLER_USERDATA: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData";
const UI_MV32_COMPONENT: &str = "3C847D4EA54DA984D87FB5FC1C59D339";

/// The setup records the folder it was run from in this key's default value: normally the CD
/// drive, such as D:\. The setup is a 32-bit program, so on 64-bit Windows the key is under
/// WOW6432Node.
const SRCDIR_KEYS: [&str; 2] =
    [r"SOFTWARE\WOW6432Node\OliverComputing\Obj_CDROM_100\SRCDIR", r"SOFTWARE\OliverComputing\Obj_CDROM_100\SRCDIR"];

/// Why a folder is searched for the data, so the user can be told where it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The folder ORC-TUI copies the CD to; the app supplies it (see `settings::data_dir`).
    Copy,
    /// The folder ORC-TUI was started from.
    CurrentFolder,
    /// The folder the program is in.
    ProgramFolder,
    /// The folder the CD's setup installs to by default.
    DefaultInstall(Setup),
    /// Where the registry says the CD's setup installed the program.
    Installed(Setup),
    /// Where the registry says the CD's setup was run from (SRCDIR).
    SetupRunFrom(Setup),
}

/// The Windows that the CD's setup ran on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setup {
    /// This computer's Windows.
    #[cfg_attr(not(windows), allow(dead_code))]
    Windows,
    /// A Wine prefix, such as ~/.wine.
    #[cfg_attr(not(unix), allow(dead_code))]
    Wine(PathBuf),
    /// A CrossOver bottle, by name.
    #[cfg_attr(not(unix), allow(dead_code))]
    CrossOver(String),
}

/// Folders searched when no path is given: the current directory and the executable's directory,
/// then the folders the CD's setup is known to have used: on Windows its default install folder
/// and, from the registry, the folders it installed to and was run from; on Linux and macOS the
/// same in each Wine prefix and CrossOver bottle. Those are only looked up if no earlier folder
/// has the data.
pub fn default_search_folders() -> impl Iterator<Item = (PathBuf, Source)> {
    let cwd = std::env::current_dir().ok().map(|p| (p, Source::CurrentFolder));
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| (p.to_path_buf(), Source::ProgramFolder)));
    cwd.into_iter().chain(exe_dir).chain(std::iter::once_with(setup_folders).flatten())
}

/// The folders the CD's setup installed to or was run from, on Windows.
#[cfg(windows)]
fn setup_folders() -> Vec<(PathBuf, Source)> {
    let program_files = ["ProgramFiles(x86)", "ProgramFiles"].into_iter().filter_map(std::env::var_os);
    let mut folders: Vec<(PathBuf, Source)> =
        program_files.map(|dir| (PathBuf::from(dir).join(INSTALL_FOLDER), Source::DefaultInstall(Setup::Windows))).collect();
    folders.extend(windows::installed_folders().into_iter().map(|p| (p, Source::Installed(Setup::Windows))));
    let srcdirs = SRCDIR_KEYS.iter().flat_map(|key| reg_paths(&windows::reg_query(&[&format!(r"HKLM\{key}"), "/ve"])));
    folders.extend(srcdirs.map(|p| (p, Source::SetupRunFrom(Setup::Windows))));
    folders
}

/// The folders the CD's setup installed to or was run from, in each Wine prefix and CrossOver
/// bottle.
#[cfg(unix)]
fn setup_folders() -> Vec<(PathBuf, Source)> {
    wine::prefixes().iter().flat_map(|prefix| wine::setup_folders(prefix)).collect()
}

#[cfg(not(any(windows, unix)))]
fn setup_folders() -> Vec<(PathBuf, Source)> {
    Vec::new()
}

/// The paths in `reg query` output, from value lines like `    <name>    REG_SZ    C:\...\ui_mv32.exe`.
#[cfg(any(windows, test))]
fn reg_paths(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|l| l.split_once("REG_SZ"))
        .map(|(_, value)| value.trim())
        .filter(|value| value.contains('\\'))
        .map(PathBuf::from)
        .collect()
}

#[cfg(windows)]
mod windows {
    use super::{reg_paths, INSTALLER_USERDATA, UI_MV32_COMPONENT};
    use std::path::{Path, PathBuf};

    /// Output of `reg query <args>`, or nothing if it fails.
    pub(super) fn reg_query(args: &[&str]) -> String {
        std::process::Command::new("reg")
            .arg("query")
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    /// The folders, for each Windows user, that the CD's setup installed ui_mv32.exe into.
    pub(super) fn installed_folders() -> Vec<PathBuf> {
        reg_query(&[INSTALLER_USERDATA])
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("HKEY_") && l.contains(r"\UserData\"))
            .flat_map(|user| reg_paths(&reg_query(&[&format!(r"{user}\Components\{UI_MV32_COMPONENT}")])))
            .filter_map(|exe| exe.parent().map(Path::to_path_buf))
            .collect()
    }

    // Functions of kernel32, which every Windows program uses, so no crate is needed for them.
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetErrorMode() -> u32;
        fn SetErrorMode(mode: u32) -> u32;
    }
    const DRIVE_CDROM: u32 = 5;
    const SEM_FAILCRITICALERRORS: u32 = 1;

    /// Stops Windows from asking to insert a disk when a folder on an empty drive is checked; the
    /// check fails quietly instead.
    pub(super) fn no_drive_dialogs() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: plain calls with no pointers.
        ONCE.call_once(|| unsafe {
            SetErrorMode(GetErrorMode() | SEM_FAILCRITICALERRORS);
        });
    }

    /// The CD and DVD drives with a disc in them, such as D:\.
    pub(super) fn disc_folders() -> Vec<PathBuf> {
        no_drive_dialogs();
        // SAFETY: no arguments; returns a bit for each drive letter in use, A: first.
        let drives = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| drives & (1 << i) != 0)
            .map(|i| format!("{}:\\", char::from(b'A' + i)))
            .filter(|root| {
                let wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
                // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
                unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_CDROM }
            })
            .map(PathBuf::from)
            // An empty drive's folder can't be read.
            .filter(|root| root.exists())
            .collect()
    }
}

/// Wine and CrossOver keep each Windows setup in a folder of its own, a "prefix" (CrossOver calls
/// it a "bottle"), holding drive C: (drive_c), the drive letters (links in dosdevices) and the
/// registry (HKEY_LOCAL_MACHINE in system.reg).
#[cfg(unix)]
mod wine {
    use super::{find_no_case, Setup, Source, INSTALLER_USERDATA, INSTALL_FOLDER, SRCDIR_KEYS, UI_MV32_COMPONENT};
    use std::fs;
    use std::path::{Path, PathBuf};

    /// The Wine prefixes and CrossOver bottles in their usual places: $WINEPREFIX, ~/.wine, and
    /// each bottle in ~/.cxoffice (CrossOver on Linux) or ~/Library/Application
    /// Support/CrossOver/Bottles (on macOS).
    pub(super) fn prefixes() -> Vec<PathBuf> {
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let mut prefixes: Vec<PathBuf> = env("WINEPREFIX").into_iter().collect();
        if let Some(home) = env("HOME") {
            prefixes.push(home.join(".wine"));
            for bottles in [home.join(".cxoffice"), home.join("Library/Application Support/CrossOver/Bottles")] {
                let mut found: Vec<PathBuf> = fs::read_dir(bottles).into_iter().flatten().flatten().map(|e| e.path()).collect();
                found.sort();
                prefixes.extend(found);
            }
        }
        let mut seen = Vec::new();
        prefixes.retain(|p| {
            let new = p.join("drive_c").is_dir() && !seen.contains(p);
            seen.push(p.clone());
            new
        });
        prefixes
    }

    /// The Windows of a prefix: a CrossOver bottle (in ~/.cxoffice or CrossOver's Bottles folder)
    /// by its name, or else a Wine prefix.
    pub(super) fn setup(prefix: &Path) -> Setup {
        let in_crossover = prefix.parent().is_some_and(|p| p.ends_with(".cxoffice") || p.ends_with("CrossOver/Bottles"));
        match prefix.file_name() {
            Some(name) if in_crossover => Setup::CrossOver(name.to_string_lossy().into_owned()),
            _ => Setup::Wine(prefix.to_path_buf()),
        }
    }

    /// The folders the CD's setup used in `prefix`: its default install folders, then the folders
    /// its registry says the setup installed to and was run from.
    pub(super) fn setup_folders(prefix: &Path) -> Vec<(PathBuf, Source)> {
        let drive_c = prefix.join("drive_c");
        let mut folders: Vec<(PathBuf, Source)> = ["Program Files (x86)", "Program Files"]
            .iter()
            .map(|pf| INSTALL_FOLDER.split('\\').fold(drive_c.join(pf), |path, part| path.join(part)))
            .map(|path| (path, Source::DefaultInstall(setup(prefix))))
            .collect();
        let registry = fs::read_to_string(prefix.join("system.reg")).unwrap_or_default();
        // The file leaves "HKLM\" off its keys.
        let userdata = INSTALLER_USERDATA.trim_start_matches(r"HKLM\").to_ascii_lowercase();
        let component = format!(r"\components\{}", UI_MV32_COMPONENT.to_ascii_lowercase());
        let exes = registry_strings(&registry, |key| key.starts_with(&userdata) && key.ends_with(&component));
        let srcdirs = registry_strings(&registry, |key| SRCDIR_KEYS.iter().any(|k| k.eq_ignore_ascii_case(key)));
        let exe_folders = exes.iter().filter_map(|exe| exe.rsplit_once('\\').map(|(folder, _)| (folder, Source::Installed(setup(prefix)))));
        let run_from = srcdirs.iter().map(|folder| (folder.as_str(), Source::SetupRunFrom(setup(prefix))));
        // Through the drive letter's link to the folder itself, as it's shown and remembered.
        let found = exe_folders.chain(run_from).filter_map(|(win, source)| Some((host_path(prefix, win)?, source)));
        folders.extend(found.map(|(path, source)| (fs::canonicalize(&path).unwrap_or(path), source)));
        folders
    }

    /// The string values of the registry keys that `wanted` accepts (given each key in lower
    /// case), from a Wine registry file. Keys are lines like
    /// `[Software\\OliverComputing\\Obj_CDROM_100\\SRCDIR] 1779187531`, and their string values
    /// follow as `"name"="value"` or `@="value"` (the key's default value), with \ and " escaped.
    pub(super) fn registry_strings(registry: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let mut in_wanted = false;
        let mut strings = Vec::new();
        for line in registry.lines() {
            if let Some((key, _)) = line.strip_prefix('[').and_then(|l| l.split_once(']')) {
                in_wanted = wanted(&unescape(key).to_ascii_lowercase());
            } else if in_wanted {
                if let Some(value) = line.split_once("=\"").and_then(|(_, v)| v.strip_suffix('"')) {
                    strings.push(unescape(value));
                }
            }
        }
        strings
    }

    /// Undoes the registry file's escapes: a backslash before \ or " for the character itself,
    /// \x and up to 4 hex digits for a UTF-16 unit of other characters. Wine writes all 4 only
    /// when a hex digit follows (Caf\x00e9bad for Caf\u{e9}bad, else Caf\xe9), and characters beyond
    /// U+FFFF as two units (\xd83d\xde00 for \u{1f600}).
    fn unescape(s: &str) -> String {
        let mut units: Vec<u16> = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            match (c, if c == '\\' { chars.next() } else { None }) {
                ('\\', Some('x')) => {
                    let mut unit = 0;
                    for _ in 0..4 {
                        let Some(digit) = chars.peek().and_then(|d| d.to_digit(16)) else { break };
                        unit = unit * 16 + digit as u16;
                        chars.next();
                    }
                    units.push(unit);
                }
                ('\\', Some(escaped)) => units.extend_from_slice(escaped.encode_utf16(&mut [0; 2])),
                _ => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
            }
        }
        String::from_utf16_lossy(&units)
    }

    /// Where a Windows path such as C:\ORC is on this computer: the prefix links each drive letter
    /// to a folder in dosdevices (c: to its drive_c, z: to /). Windows paths ignore case, and the
    /// registry may record one in capitals, so each folder is matched ignoring case.
    pub(super) fn host_path(prefix: &Path, win: &str) -> Option<PathBuf> {
        let (drive, rest) = win.split_once(':')?;
        if drive.len() != 1 || !drive.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let root = prefix.join("dosdevices").join(format!("{}:", drive.to_ascii_lowercase()));
        let parts = rest.split('\\').filter(|part| !part.is_empty());
        Some(parts.fold(root, |path, part| find_no_case(&path, part).unwrap_or_else(|| path.join(part))))
    }
}

/// The folders of the CDs and DVDs in the computer's drives, such as D:\ on Windows,
/// `/run/media/<user>/<label>` on Linux or `/Volumes/<label>` on macOS. Empty drives aren't listed.
pub fn disc_folders() -> Vec<PathBuf> {
    #[cfg(windows)]
    return windows::disc_folders();
    #[cfg(target_os = "linux")]
    return linux_disc_mounts(&fs::read_to_string("/proc/self/mounts").unwrap_or_default());
    #[cfg(target_os = "macos")]
    return macos_disc_mounts(
        &std::process::Command::new("/sbin/mount").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default(),
    );
    #[allow(unreachable_code)]
    Vec::new()
}

/// On Linux, the CD and DVD drives (such as /dev/sr0) with a disc in them that isn't mounted:
/// some desktops, such as KDE, open a disc only when it's clicked in the file manager.
/// Elsewhere, none: Windows and macOS open discs by themselves.
pub fn unmounted_discs() -> Vec<String> {
    #[cfg(target_os = "linux")]
    {
        let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mounted: Vec<&str> = mounts.lines().filter_map(|l| l.split(' ').next()).collect();
        let mut drives: Vec<String> = fs::read_dir("/sys/block")
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("sr"))
            // A drive's size is 0 while it has no disc.
            .filter(|name| {
                fs::read_to_string(format!("/sys/block/{name}/size")).is_ok_and(|s| s.trim().parse::<u64>().is_ok_and(|n| n > 0))
            })
            .map(|name| format!("/dev/{name}"))
            .filter(|device| !mounted.contains(&device.as_str()))
            .collect();
        drives.sort();
        return drives;
    }
    #[allow(unreachable_code)]
    Vec::new()
}

/// Mounts the disc in `device` (from `unmounted_discs`) as the file manager does, with
/// udisksctl, which doesn't ask for a password for a disc on most desktops. On failure, the reason.
pub fn mount_disc(device: &str) -> Result<(), String> {
    let output = std::process::Command::new("udisksctl")
        .args(["mount", "--no-user-interaction", "--block-device", device])
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                "udisksctl isn't installed".to_string()
            } else {
                format!("couldn't run udisksctl: {e}")
            }
        })?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    // udisksctl's errors read "Error mounting /dev/sr0: GDBus.Error:<name>: <reason>".
    let reason = error.trim().rsplit(": ").next().unwrap_or_default();
    Err(if reason.is_empty() { "udisksctl failed".into() } else { reason.trim_end_matches('.').to_string() })
}

/// Whether Linux can't read CDs until the computer is restarted: its kernel was updated after it
/// started, which removes the running kernel's modules, so the CD drive's driver (sr_mod) or the
/// CD file system (iso9660), if not already loaded, can't be. Elsewhere, false.
pub fn cds_need_restart() -> bool {
    #[cfg(target_os = "linux")]
    {
        let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        let modules_gone = kernel_replaced(release.trim(), &[Path::new("/lib/modules"), Path::new("/usr/lib/modules")]);
        let driver = Path::new("/sys/module/sr_mod").exists();
        let file_system = fs::read_to_string("/proc/filesystems").unwrap_or_default().lines().any(|l| l.trim_end().ends_with("iso9660"));
        return modules_gone && !(driver && file_system);
    }
    #[allow(unreachable_code)]
    false
}

/// Whether the modules folders (`modules`) hold another kernel's modules but not those of the
/// running `release`, as after a kernel update. Without any modules (in a container, say, or with
/// a kernel that has none) there's nothing a restart would bring back.
#[cfg(any(target_os = "linux", test))]
fn kernel_replaced(release: &str, modules: &[&Path]) -> bool {
    !release.is_empty()
        && modules.iter().all(|dir| !dir.join(release).exists())
        && modules.iter().any(|dir| fs::read_dir(dir).is_ok_and(|mut kernels| kernels.next().is_some()))
}

/// The file systems of CDs and DVDs: ISO 9660 (cd9660 on macOS) and UDF.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
const DISC_FILE_SYSTEMS: [&str; 3] = ["iso9660", "cd9660", "udf"];

/// The folders of the discs in Linux's list of mounts (/proc/self/mounts). Its lines read
/// `<device> <folder> <type> <options> 0 0`, with spaces and other special characters in names
/// written in octal, such as \040 for a space.
#[cfg(any(target_os = "linux", test))]
fn linux_disc_mounts(mounts: &str) -> Vec<PathBuf> {
    let unoctal = |s: &str| {
        let bytes = s.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let code = bytes.get(i + 1..i + 4).and_then(|d| u8::from_str_radix(std::str::from_utf8(d).ok()?, 8).ok());
            match code {
                Some(byte) if bytes[i] == b'\\' => {
                    out.push(byte);
                    i += 4;
                }
                _ => {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let (_device, folder, kind) = (fields.next()?, fields.next()?, fields.next()?);
            DISC_FILE_SYSTEMS.contains(&kind).then(|| PathBuf::from(unoctal(folder)))
        })
        .collect()
}

/// The folders of the discs in the output of macOS's `mount`, whose lines read
/// `<device> on <folder> (<type>, <options>)`.
#[cfg(any(target_os = "macos", test))]
fn macos_disc_mounts(mounts: &str) -> Vec<PathBuf> {
    mounts
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once(" on ")?;
            let (folder, details) = rest.rsplit_once(" (")?;
            let kind = details.split([',', ')']).next()?;
            DISC_FILE_SYSTEMS.contains(&kind).then(|| PathBuf::from(folder))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_both_obj_aaa_and_cnt_idx() {
        let dir = std::env::temp_dir().join(format!("orc-tui-locate-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("obj.aaa"), "").unwrap();
        assert!(locate_title(&dir).is_none());
        fs::write(dir.join("Cnt.Idx"), "").unwrap();
        // Names compare without case: on Windows and macOS the exact "OBJ.aaa" is found too.
        let found = |p: &Path, name: &str| {
            p.parent() == Some(dir.as_path()) && p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name))
        };
        let loc = locate_title(&dir).unwrap();
        assert!(found(&loc.title, "OBJ.aaa") && found(&loc.index, "CNT.IDX"));
        // The path of a file in the folder stands for the folder.
        assert!(found(&locate_title(&dir.join("obj.aaa")).unwrap().title, "OBJ.aaa"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_discs_in_the_lists_of_mounts() {
        let linux = "/dev/nvme0n1p2 / btrfs rw,noatime 0 0\n\
                     /dev/sr0 /run/media/alice/ORC\\040CD iso9660 ro,nosuid,nodev,relatime,uid=1000 0 0\n\
                     /dev/sr1 /media/dvd udf ro 0 0\n\
                     tmpfs /tmp tmpfs rw 0 0\n";
        assert_eq!(linux_disc_mounts(linux), [PathBuf::from("/run/media/alice/ORC CD"), PathBuf::from("/media/dvd")]);
        let macos = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                     /dev/disk4 on /Volumes/ORC (cd9660, local, nodev, nosuid, read-only, noowners, mounted by alice)\n\
                     /dev/disk5 on /Volumes/My (Old) Disc (udf, local, nodev, nosuid, read-only)\n";
        assert_eq!(macos_disc_mounts(macos), [PathBuf::from("/Volumes/ORC"), PathBuf::from("/Volumes/My (Old) Disc")]);
    }

    #[test]
    fn a_restart_is_needed_only_when_another_kernels_modules_replaced_the_running_ones() {
        let dir = std::env::temp_dir().join(format!("orc-tui-modules-{}", std::process::id()));
        let (lib, usr) = (dir.join("lib"), dir.join("usr"));
        fs::create_dir_all(&lib).unwrap();
        fs::create_dir_all(&usr).unwrap();
        let replaced = || kernel_replaced("7.3.5-1", &[&lib, &usr]);
        // No modules at all, as in a container: a restart wouldn't help.
        assert!(!replaced());
        fs::create_dir(usr.join("7.3.5-2")).unwrap();
        assert!(replaced());
        fs::create_dir(lib.join("7.3.5-1")).unwrap();
        assert!(!replaced());
        assert!(!kernel_replaced("", &[&lib, &usr]));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn reads_wine_registry_values() {
        let registry = "WINE REGISTRY Version 2\n;; All keys relative to \\\\Machine\n\n\
                        [Software\\\\Wow6432Node\\\\OliverComputing\\\\Obj_CDROM_100\\\\SRCDIR] 1779187531\n\
                        #time=1dce77c9d906872\n\
                        @=\"Z:\\\\HOME\\\\ALICE\\\\Caf\\xe9 \\\"CD\\\"\\\\\"\n\n\
                        [Software\\\\Wow6432Node\\\\OliverComputing\\\\Obj_CDROM_100\\\\password] 1779187531\n\
                        @=\"secret\"\n";
        let srcdir = |key: &str| key == r"software\wow6432node\olivercomputing\obj_cdrom_100\srcdir";
        assert_eq!(wine::registry_strings(registry, srcdir), [r#"Z:\HOME\ALICE\Café "CD"\"#]);
        // As Wine 11 wrote "Café Cafébad 😀x": 4 digits only before a hex digit, and the emoji in
        // two UTF-16 units.
        let registry = "[Software\\\\Test] 1795556654\n\"p\"=\"Caf\\xe9 Caf\\x00e9bad \\xd83d\\xde00x\"\n";
        assert_eq!(wine::registry_strings(registry, |key| key == r"software\test"), ["Café Cafébad 😀x"]);
    }

    /// A Wine prefix where the CD's setup was installed to C:\ORC from D:\SUB, with D: a folder.
    #[cfg(unix)]
    #[test]
    fn finds_the_setups_folders_in_a_wine_prefix() {
        let dir = std::env::temp_dir().join(format!("orc-tui-wine-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let prefix = dir.join("prefix");
        fs::create_dir_all(prefix.join("drive_c/ORC")).unwrap();
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        fs::create_dir_all(dir.join("cd/Sub")).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
        std::os::unix::fs::symlink(dir.join("cd"), prefix.join("dosdevices/d:")).unwrap();
        for file in ["drive_c/ORC/OBJ.aaa", "drive_c/ORC/CNT.IDX"] {
            fs::write(prefix.join(file), "").unwrap();
        }
        let registry = "[Software\\\\Microsoft\\\\Windows\\\\CurrentVersion\\\\Installer\\\\UserData\\\\S-1-5-18\\\\Components\\\\3C847D4EA54DA984D87FB5FC1C59D339] 1779187780\n\
                        \"8A5D74F41C5142448915DA106AC6BA2B\"=\"C:\\\\orc\\\\ui_mv32.exe\"\n\n\
                        [Software\\\\Wow6432Node\\\\OliverComputing\\\\Obj_CDROM_100\\\\SRCDIR] 1779187531\n\
                        @=\"D:\\\\SUB\\\\\"\n";
        fs::write(prefix.join("system.reg"), registry).unwrap();

        let found = wine::setup_folders(&prefix);
        let wine = || Setup::Wine(prefix.clone());
        let sources: Vec<Source> = found.iter().map(|(_, s)| s.clone()).collect();
        assert_eq!(
            sources,
            [Source::DefaultInstall(wine()), Source::DefaultInstall(wine()), Source::Installed(wine()), Source::SetupRunFrom(wine())]
        );
        let folders: Vec<PathBuf> = found.into_iter().map(|(p, _)| p).collect();
        let default = |pf: &str| prefix.join("drive_c").join(pf).join("Oliver Computing/The Objectivism Research CDROM");
        // The registry's paths are matched ignoring case (C:\orc is drive_c/ORC, D:\SUB is cd/Sub),
        // and followed through the drive letters' links.
        let real = |p: PathBuf| fs::canonicalize(p).unwrap();
        assert_eq!(
            folders,
            [default("Program Files (x86)"), default("Program Files"), real(prefix.join("drive_c/ORC")), real(dir.join("cd/Sub"))]
        );
        assert!(locate_title(&folders[2]).is_some());
        assert_eq!(wine::host_path(&prefix, "not a path"), None);
        // A CrossOver bottle is named; anything else is a Wine prefix.
        assert_eq!(wine::setup(Path::new("/home/alice/.cxoffice/ORC")), Setup::CrossOver("ORC".into()));
        let bottles = Path::new("/Users/alice/Library/Application Support/CrossOver/Bottles/Reader");
        assert_eq!(wine::setup(bottles), Setup::CrossOver("Reader".into()));
        assert_eq!(wine::setup(Path::new("/home/alice/.wine")), Setup::Wine("/home/alice/.wine".into()));
        // A folder of the user's that happens to be called Bottles isn't CrossOver's.
        assert_eq!(wine::setup(Path::new("/home/alice/Bottles/ORC")), Setup::Wine("/home/alice/Bottles/ORC".into()));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_install_paths_from_reg_output() {
        // As printed by `reg query` for the key in the Installer's UserData.
        let output = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Installer\\UserData\\S-1-5-18\\Components\\3C847D4EA54DA984D87FB5FC1C59D339\r\n    \
                      8A5D74F41C5142448915DA106AC6BA2B    REG_SZ    C:\\Program Files (x86)\\Oliver Computing\\The Objectivism Research CDROM\\ui_mv32.exe\r\n\r\n";
        assert_eq!(
            reg_paths(output),
            [PathBuf::from(r"C:\Program Files (x86)\Oliver Computing\The Objectivism Research CDROM\ui_mv32.exe")]
        );
        assert!(reg_paths("    (Default)    REG_SZ    (value not set)\r\n").is_empty());
        assert!(reg_paths("ERROR: The system was unable to find the specified registry key or value.").is_empty());
    }
}
