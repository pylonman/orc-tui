//! Reading the Objectivism Research CD-ROM's data files.
//! - OBJ.aaa is a MediaView "title": a container of internal files (`container`). `title` loads
//!   its phrases, fonts, books and topics; `record` decodes one paragraph or table row.
//! - CNT.IDX is the table of contents (`contents`).
//! - `find_files` finds the two files: in folders, install folders and on CDs.

mod container;
mod contents;
mod find_files;
mod record;
mod title;

pub use contents::{books, load_library, LibraryEntry};
pub use find_files::{
    cds_need_restart, default_search_folders, disc_folders, locate_title, mount_disc, unmounted_discs, Setup, Source, TitleLocation,
};
pub use title::{Align, Paragraph, Span, Title, Topic};

/// The CD's data, for the tests marked `#[ignore]`: set ORC_DATA to the folder holding OBJ.aaa.
#[cfg(test)]
pub fn test_data() -> (TitleLocation, Title) {
    let folder = std::env::var_os("ORC_DATA").expect("set ORC_DATA to the folder holding OBJ.aaa");
    let loc = locate_title(std::path::Path::new(&folder)).expect("ORC data in ORC_DATA");
    let title = Title::open(&loc.title).expect("readable title");
    (loc, title)
}
