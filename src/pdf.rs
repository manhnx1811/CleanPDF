//! Everything that talks to MuPDF. No user interface code.
mod content;
pub mod geom;
pub mod page;

pub use geom::Rect;
pub use mupdf::pdf::{PdfDocument, PdfPage};
