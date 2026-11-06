//! Finding the Objectivism Research CD-ROM's data files (OBJ.aaa and CNT.IDX) on disk, including
//! where the CD's setup installed them on Windows.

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

/// Output of `reg query <key>`, or nothing if it fails.
fn reg_query(key: &str) -> String {
    std::process::Command::new("reg")
        .args(["query", key])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// The paths in `reg query` output, from value lines like `    <name>    REG_SZ    C:\...\ui_mv32.exe`.
fn reg_paths(output: &str) -> Vec<PathBuf> {
    output
        .lines()
        .filter_map(|l| l.split_once("REG_SZ"))
        .map(|(_, value)| value.trim())
        .filter(|value| value.contains('\\'))
        .map(PathBuf::from)
        .collect()
}

/// The folders, for each Windows user, that the CD's setup installed ui_mv32.exe into.
fn installed_folders() -> Vec<PathBuf> {
    reg_query(INSTALLER_USERDATA)
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("HKEY_") && l.contains(r"\UserData\"))
        .flat_map(|user| reg_paths(&reg_query(&format!(r"{user}\Components\{UI_MV32_COMPONENT}"))))
        .filter_map(|exe| exe.parent().map(Path::to_path_buf))
        .collect()
}

/// Folders searched when no path is given: the current directory and the executable's directory;
/// on Windows also the CD's default install folder, then wherever the registry says its setup
/// installed the program. The registry is only asked if no earlier folder has the data.
pub fn default_search_folders() -> impl Iterator<Item = PathBuf> {
    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let program_files: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter(|_| cfg!(windows))
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join(INSTALL_FOLDER))
        .collect();
    let installed = std::iter::once_with(|| if cfg!(windows) { installed_folders() } else { Vec::new() }).flatten();
    cwd.into_iter().chain(exe_dir).chain(program_files).chain(installed)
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
