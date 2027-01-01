//! Reading the Objectivism Research CD-ROM's data files.
//! - OBJ.aaa is a MediaView "title": a container of internal files (`container`). `title` loads
//!   its phrases, fonts, books and topics, and `lz77` decompresses the phrases and topics. `record`
//!   decodes one paragraph or table row into the types in `model`, and `phrases` expands its text.
//! - CNT.IDX is the table of contents (`contents`).
//! - `find_files` finds the two files: in folders, install folders and on CDs.
//! - Their text is Windows-1252, converted to UTF-8 by `cp1252`.

mod container;
mod contents;
mod cp1252;
mod find_files;
mod lz77;
mod model;
mod phrases;
mod record;
mod title;

pub use container::Error;
pub use contents::{books, load_library, LibraryEntry};
pub use find_files::{
    cds_need_restart, default_search_folders, disc_folders, locate_title, mount_disc, unmounted_discs, Setup, Source, TitleLocation,
};
pub use model::{Align, Chapter, Paragraph, Span, SPACE};
pub use title::{Title, Topic};

/// The internal file at the end of the CD's OBJ.aaa: 432 MB of filler that only pads out the CD.
const FILLER: &str = "SPACEFILE.XYZ";

/// How much of OBJ.aaa at `path` a copy needs: everything up to the filler at its end, which
/// nothing reads, keeping the filler's 9-byte file header so the directory still points at a whole
/// one. On the CD that's 27 of 459 MB. None if the file has no filler there, or it's already cut
/// off, so the file is copied whole.
pub fn needed_length(path: &std::path::Path) -> Option<u64> {
    let mut file = container::DataFile::open(path).ok()?;
    let filler = u64::from(*file.directory().get(FILLER)?);
    let end = file.end_without(FILLER).ok()?;
    let size = std::fs::metadata(path).ok()?.len();
    let needed = filler + 9;
    // Everything else ends before the filler starts, and there's more to the file than needed.
    (end <= filler && needed < size).then_some(needed)
}

/// The CD's data, for the tests marked `#[ignore]`: set ORC_DATA to the folder holding OBJ.aaa.
#[cfg(test)]
pub fn test_data() -> (TitleLocation, Title) {
    let folder = std::env::var_os("ORC_DATA").expect("set ORC_DATA to the folder holding OBJ.aaa");
    let loc = locate_title(std::path::Path::new(&folder)).expect("ORC data in ORC_DATA");
    let title = Title::open(&loc.title, false).expect("readable title");
    (loc, title)
}
