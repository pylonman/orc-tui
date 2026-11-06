//! Reading the Objectivism Research CD-ROM's data files.
//! - OBJ.aaa is a MediaView "title": a container of internal files (`container`). `title` loads
//!   its phrases, fonts, books and topics; `record` decodes one paragraph or table row.
//! - CNT.IDX is the table of contents (`contents`).
//! - `find_files` finds the two files on disk.

mod container;
mod contents;
mod find_files;
mod record;
mod title;

pub use contents::{load_library, LibraryEntry};
pub use find_files::{default_search_folders, locate_title, TitleLocation};
pub use title::{Align, Paragraph, Span, Title, Topic};
